// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a window says it shows (`wp_content_type_v1`), told to Live when it
//! changes: its variable refresh follows it (A38).
//!
//! The protocol's state is double-buffered on the surface and applies with
//! a commit; the window's root surface speaks for the window. Live hears of
//! it only once the window is open (right after `Opened`), then on each
//! root commit that changes it, so a window Live never saw leaves nothing
//! behind there.

use smithay::{
    reexports::wayland_protocols::wp::content_type::v1::server::wp_content_type_v1::Type,
    wayland::{compositor::with_states, content_type::ContentTypeSurfaceCachedState},
};

use super::{ContentKind, FromFloor, ServerState};

impl ServerState {
    /// Tell Live what window `index` says it shows, if that changed since
    /// it was last told. Only an open (mapped) window is told.
    pub(super) fn sync_content_kind(&mut self, index: usize) {
        let w = &self.windows[index];
        if !w.mapped {
            return;
        }
        let Some(root) = w.surface.as_ref() else {
            return;
        };
        let kind = with_states(root, |states| {
            let mut cached = states.cached_state.get::<ContentTypeSurfaceCachedState>();
            kind_of(*cached.current().content_type())
        });
        let w = &mut self.windows[index];
        if kind != w.content_kind {
            w.content_kind = kind;
            self.out.send(FromFloor::Content { window: w.id, kind });
        }
    }
}

/// The protocol's type as Live's kind; an unknown value (a newer protocol
/// version) says nothing.
fn kind_of(value: Type) -> ContentKind {
    match value {
        Type::Photo => ContentKind::Photo,
        Type::Video => ContentKind::Video,
        Type::Game => ContentKind::Game,
        _ => ContentKind::None,
    }
}
