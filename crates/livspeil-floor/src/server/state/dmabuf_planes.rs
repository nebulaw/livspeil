// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The places of DMA-BUF planes among their client's files (A94).
//!
//! Each plane is a file, held from the request that hands it over until its
//! buffer goes. Smithay keeps the files, first with the parameters object,
//! then in the [`Dmabuf`], which its commits share; the places follow them
//! here. A buffer's are given back once nothing has the `Dmabuf`, which
//! is looked at when a client needs a place it does not have, and now and
//! then so that the list stays as short as what lives.

use std::collections::HashMap;

use smithay::backend::allocator::dmabuf::{Dmabuf, WeakDmabuf};
use smithay::reexports::wayland_protocols::wp::linux_dmabuf::zv1::server::{
    zwp_linux_buffer_params_v1::{self, ZwpLinuxBufferParamsV1},
    zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1,
    zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
};
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, Resource,
    backend::{ClientId, ObjectId},
    delegate_dispatch, delegate_global_dispatch,
    protocol::wl_buffer::WlBuffer,
};
use smithay::wayland::dmabuf::{
    DmabufData, DmabufFeedbackData, DmabufGlobalData, DmabufParamsData, DmabufState,
};

use super::{ServerState, client_files::HeldFile};

/// Buffers listed before the first look for gone ones.
const FIRST_SWEEP: usize = 64;

/// The places of every plane the Floor holds.
#[derive(Debug, Default)]
pub(super) struct Planes {
    /// Planes added to parameters no buffer was made of yet.
    added: HashMap<ObjectId, Vec<HeldFile>>,
    /// Those of the buffer being made now, until it is accepted.
    importing: Vec<HeldFile>,
    imported: Vec<(WeakDmabuf, Vec<HeldFile>)>,
    /// How long `imported` gets before gone buffers are looked for.
    sweep_at: usize,
}

impl Planes {
    /// The buffer being made is accepted: its places last as long as it.
    pub(super) fn accepted(&mut self, dmabuf: &Dmabuf) {
        if self.imported.len() >= self.sweep_at.max(FIRST_SWEEP) {
            self.sweep();
            self.sweep_at = 2 * self.imported.len();
        }
        let places = std::mem::take(&mut self.importing);
        self.imported.push((dmabuf.weak(), places));
    }

    /// Give back the places of buffers that are gone.
    pub(super) fn sweep(&mut self) {
        self.imported.retain(|(dmabuf, _)| !dmabuf.is_gone());
    }
}

// Smithay's `delegate_dmabuf!`, but the parameters' requests pass here.
delegate_global_dispatch!(ServerState: [ZwpLinuxDmabufV1: DmabufGlobalData] => DmabufState);
delegate_dispatch!(ServerState: [ZwpLinuxDmabufV1: DmabufData] => DmabufState);
delegate_dispatch!(ServerState: [WlBuffer: Dmabuf] => DmabufState);
delegate_dispatch!(ServerState: [ZwpLinuxDmabufFeedbackV1: DmabufFeedbackData] => DmabufState);

impl Dispatch<ZwpLinuxBufferParamsV1, DmabufParamsData> for ServerState {
    fn request(
        state: &mut Self,
        client: &Client,
        params: &ZwpLinuxBufferParamsV1,
        request: zwp_linux_buffer_params_v1::Request,
        data: &DmabufParamsData,
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        use zwp_linux_buffer_params_v1::{Error, Request};
        match &request {
            Request::Add { .. } => match state.take_file(client) {
                Ok(place) => state
                    .planes
                    .added
                    .entry(params.id())
                    .or_default()
                    .push(place),
                Err(full) => {
                    params.post_error(Error::Incomplete, full.to_string());
                    return;
                }
            },
            Request::Create { .. } | Request::CreateImmed { .. } => {
                state.planes.importing =
                    state.planes.added.remove(&params.id()).unwrap_or_default();
            }
            _ => {}
        }
        <DmabufState as Dispatch<ZwpLinuxBufferParamsV1, DmabufParamsData, Self>>::request(
            state, client, params, request, data, dh, data_init,
        );
        // A buffer refused holds none.
        state.planes.importing.clear();
    }

    fn destroyed(
        state: &mut Self,
        client: ClientId,
        params: &ZwpLinuxBufferParamsV1,
        data: &DmabufParamsData,
    ) {
        state.planes.added.remove(&params.id());
        <DmabufState as Dispatch<ZwpLinuxBufferParamsV1, DmabufParamsData, Self>>::destroyed(
            state, client, params, data,
        );
    }
}
