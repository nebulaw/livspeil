// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which connector the seat's screen lights, with its mode and a CRTC
//! (feature `session`): at the start, and at each look after udev said the
//! GPU changed (A74).

use smithay::backend::drm::DrmDevice;
use smithay::reexports::drm::control::{
    Device as ControlDevice, Mode, ResourceHandles, connector, crtc, property,
};

use super::backend::{SessionError, ctx};
use super::monitor::Output;
use super::pick_mode;
use super::probe::{connector_name, mode_info};

/// `link-status` says the link failed (`DRM_MODE_LINK_STATUS_BAD`).
const LINK_BAD: property::RawValue = 1;
/// `link-status` asks for the link to be trained again
/// (`DRM_MODE_LINK_STATUS_GOOD`).
const LINK_GOOD: property::RawValue = 0;

/// A connector to light.
#[derive(Debug)]
pub(super) struct Pick {
    pub(super) connector: connector::Handle,
    pub(super) crtc: crtc::Handle,
    pub(super) mode: Mode,
    pub(super) name: String,
    /// The monitor's size in millimetres, when it says.
    pub(super) size_mm: Option<(u32, u32)>,
    /// The connector's `link-status` property, when the kernel says its link
    /// failed and the mode must be set again.
    pub(super) bad_link: Option<property::Handle>,
}

impl Pick {
    /// The monitor as a screen is made for it.
    pub(super) fn output(&self) -> Output {
        let info = mode_info(&self.mode);
        Output {
            connector: self.name.clone(),
            size: (u32::from(info.size.0), u32::from(info.size.1)),
            refresh_mhz: info.refresh_mhz,
            size_mm: self.size_mm,
        }
    }

    /// Ask the kernel to train the failed link again: with an atomic driver
    /// the property is set in a commit that may set the mode, the way the
    /// kernel documents for `link-status`.
    pub(super) fn relink(&self, drm: &DrmDevice) -> std::io::Result<()> {
        match self.bad_link {
            Some(prop) => drm.set_property(self.connector, prop, LINK_GOOD),
            None => Ok(()),
        }
    }
}

/// The connector the screen keeps when it can: its name and CRTC.
#[derive(Clone, Copy, Debug)]
pub(super) struct Keep<'a> {
    pub(super) name: &'a str,
    pub(super) crtc: crtc::Handle,
}

/// The connector named `wanted`, or else `keep`'s when it is connected, or
/// else the first connected one, with its mode ([`pick_mode`]) and a CRTC:
/// `keep`'s when it can drive the connector, else the one driving it now,
/// else a free one it can use; `None` when none is connected with one. As
/// DRM master, so the monitor is probed again.
///
/// # Errors
/// When the device's resources cannot be read.
pub(super) fn pick_output(
    drm: &DrmDevice,
    wanted: Option<&str>,
    keep: Option<Keep<'_>>,
) -> Result<Option<Pick>, SessionError> {
    let resources = drm
        .resource_handles()
        .map_err(|e| ctx("DRM resources", e))?;
    let mut used: Vec<crtc::Handle> = Vec::new();
    let mut connectors = Vec::new();
    for handle in resources.connectors() {
        let Ok(info) = drm.get_connector(*handle, true) else {
            continue;
        };
        if let Some(crtc) = current_crtc(drm, &info) {
            used.push(crtc);
        }
        connectors.push((connector_name(&info), info));
    }
    // The kept connector first; the order is stable otherwise.
    connectors.sort_by_key(|(name, _)| keep.is_none_or(|k| k.name != name));
    for (name, info) in connectors {
        if wanted.is_some_and(|w| w != name) || info.state() != connector::State::Connected {
            continue;
        }
        let modes: Vec<_> = info.modes().iter().map(mode_info).collect();
        let Some(index) = pick_mode(&modes) else {
            continue;
        };
        let possible = possible_crtcs(drm, &resources, &info);
        let crtc = keep
            .map(|k| k.crtc)
            .filter(|c| possible.contains(c))
            .or_else(|| current_crtc(drm, &info))
            .or_else(|| possible.into_iter().find(|c| !used.contains(c)));
        if let Some(crtc) = crtc {
            return Ok(Some(Pick {
                connector: info.handle(),
                crtc,
                mode: info.modes()[index],
                bad_link: bad_link(drm, info.handle()),
                name,
                size_mm: info.size(),
            }));
        }
    }
    Ok(None)
}

/// Why [`pick_output`] found nothing.
pub(super) fn nothing_picked(wanted: Option<&str>) -> SessionError {
    SessionError::Failed(match wanted {
        Some(w) => format!("connector {w} is not connected or has no free CRTC"),
        None => "no connected connector with a free CRTC".into(),
    })
}

/// The CRTC driving the connector now, if any.
fn current_crtc(drm: &DrmDevice, info: &connector::Info) -> Option<crtc::Handle> {
    info.current_encoder()
        .and_then(|e| drm.get_encoder(e).ok())
        .and_then(|e| e.crtc())
}

/// The CRTCs that can drive the connector.
fn possible_crtcs(
    drm: &DrmDevice,
    resources: &ResourceHandles,
    info: &connector::Info,
) -> Vec<crtc::Handle> {
    info.encoders()
        .iter()
        .filter_map(|e| drm.get_encoder(*e).ok())
        .flat_map(|e| resources.filter_crtcs(e.possible_crtcs()))
        .collect()
}

/// The connector's `link-status` property, when it says the link failed.
fn bad_link(drm: &DrmDevice, connector: connector::Handle) -> Option<property::Handle> {
    let properties = drm.get_properties(connector).ok()?;
    let (handles, values) = properties.as_props_and_values();
    handles
        .iter()
        .zip(values)
        .filter(|(_, value)| **value == LINK_BAD)
        .find_map(|(handle, _)| {
            let info = drm.get_property(*handle).ok()?;
            (info.name().to_bytes() == b"link-status").then_some(*handle)
        })
}
