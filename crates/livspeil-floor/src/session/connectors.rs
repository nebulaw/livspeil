// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which connector the seat's screen lights, with its mode and a CRTC
//! (feature `session`).

use smithay::backend::drm::DrmDevice;
use smithay::reexports::drm::control::{Device as ControlDevice, Mode, connector, crtc};

use super::backend::{SessionError, ctx};
use super::pick_mode;
use super::probe::{connector_name, mode_info};

/// A connector to light.
pub(super) struct Pick {
    pub(super) connector: connector::Handle,
    pub(super) crtc: crtc::Handle,
    pub(super) mode: Mode,
    pub(super) name: String,
    /// The monitor's size in millimetres, when it says.
    pub(super) size_mm: Option<(u32, u32)>,
}

/// The connector named `wanted`, or the first connected one, with its
/// mode ([`pick_mode`]) and a CRTC: the one driving it now, else a free
/// one it can use. As DRM master, so the monitor is probed again.
pub(super) fn pick_output(drm: &DrmDevice, wanted: Option<&str>) -> Result<Pick, SessionError> {
    let resources = drm
        .resource_handles()
        .map_err(|e| ctx("DRM resources", e))?;
    let mut used: Vec<crtc::Handle> = Vec::new();
    let mut connectors = Vec::new();
    for handle in resources.connectors() {
        let Ok(info) = drm.get_connector(*handle, true) else {
            continue;
        };
        if let Some(crtc) = info
            .current_encoder()
            .and_then(|e| drm.get_encoder(e).ok())
            .and_then(|e| e.crtc())
        {
            used.push(crtc);
        }
        connectors.push(info);
    }
    for info in &connectors {
        let name = connector_name(info);
        if wanted.is_some_and(|w| w != name) || info.state() != connector::State::Connected {
            continue;
        }
        let modes: Vec<_> = info.modes().iter().map(mode_info).collect();
        let Some(index) = pick_mode(&modes) else {
            continue;
        };
        let current = info
            .current_encoder()
            .and_then(|e| drm.get_encoder(e).ok())
            .and_then(|e| e.crtc());
        let crtc = current.or_else(|| {
            info.encoders()
                .iter()
                .filter_map(|e| drm.get_encoder(*e).ok())
                .flat_map(|e| resources.filter_crtcs(e.possible_crtcs()))
                .find(|c| !used.contains(c))
        });
        if let Some(crtc) = crtc {
            return Ok(Pick {
                connector: info.handle(),
                crtc,
                mode: info.modes()[index],
                name,
                size_mm: info.size(),
            });
        }
    }
    Err(SessionError::Failed(match wanted {
        Some(w) => format!("connector {w} is not connected or has no free CRTC"),
        None => "no connected connector with a free CRTC".into(),
    }))
}
