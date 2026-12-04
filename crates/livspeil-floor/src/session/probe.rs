// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the GPUs drive, read without DRM master: safe to run while
//! another desktop has the screen (`floor-tty --list`).
//!
//! Only queries that need no master are made: the driver's name and
//! capabilities, the resources, each connector without probing it again
//! (its modes as the kernel last read them), encoders, planes and their
//! properties and `IN_FORMATS` blob. The client capabilities set
//! (universal planes, atomic) change what this file sees and nothing
//! else. Nothing is allocated, set or flipped, and no session is taken.

use std::fs::{File, OpenOptions};
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};

use smithay::backend::drm::{DrmNode, NodeType};
use smithay::reexports::drm::control::{
    Device as ControlDevice, ModeFlags, ModeTypeFlags, ResourceHandles, connector, plane, property,
};
use smithay::reexports::drm::{ClientCapability, Device as BasicDevice, DriverCapability};

use super::{MOD_INVALID, parse_in_formats, refresh_mhz};

/// A GPU's primary node (`/dev/dri/cardN`), for queries.
struct Card(File);

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl BasicDevice for Card {}
impl ControlDevice for Card {}

/// Why a GPU could not be read.
#[derive(Debug)]
pub struct ProbeError(pub String);

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ProbeError {}

fn err(what: &str, e: impl std::fmt::Display) -> ProbeError {
    ProbeError(format!("{what}: {e}"))
}

/// What a GPU drives.
#[derive(Clone, Debug)]
pub struct Gpu {
    /// Its primary node (`/dev/dri/card1`).
    pub path: PathBuf,
    /// Its driver (`nvidia-drm`).
    pub driver: String,
    /// The firmware showed the boot console on it (the primary GPU).
    pub boot_vga: bool,
    /// Its render node (`dev_t`), the one Live must draw on.
    pub render_node: Option<u64>,
    /// It takes atomic modesetting.
    pub atomic: bool,
    /// Its framebuffers take explicit modifiers (`ADDFB2_MODIFIERS`).
    pub modifiers: bool,
    /// Its CRTCs, by id.
    pub crtcs: Vec<u32>,
    /// Its connectors.
    pub connectors: Vec<Connector>,
    /// Its planes.
    pub planes: Vec<Plane>,
}

/// A connector and what the kernel last read of its monitor.
#[derive(Clone, Debug)]
pub struct Connector {
    /// Its id.
    pub id: u32,
    /// Its name, as compositors write it (`DP-1`).
    pub name: String,
    /// A monitor is connected.
    pub connected: bool,
    /// The monitor's size in millimetres, when known.
    pub size_mm: Option<(u32, u32)>,
    /// Its modes.
    pub modes: Vec<ModeInfo>,
    /// The CRTC driving it now, if any.
    pub crtc: Option<u32>,
    /// The CRTCs that could drive it.
    pub possible_crtcs: Vec<u32>,
}

/// A mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModeInfo {
    /// Width and height in pixels.
    pub size: (u16, u16),
    /// Refresh in millihertz.
    pub refresh_mhz: u32,
    /// The monitor prefers it.
    pub preferred: bool,
    /// Interlaced (never used).
    pub interlaced: bool,
    /// Its name (`2560x1440`).
    pub name: String,
}

/// What a plane is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaneKind {
    /// The CRTC's main picture: the one the screen's buffers go on.
    Primary,
    /// Above or below it.
    Overlay,
    /// The cursor.
    Cursor,
}

/// A plane and the layouts it shows.
#[derive(Clone, Debug)]
pub struct Plane {
    /// Its id.
    pub id: u32,
    /// What it is for.
    pub kind: PlaneKind,
    /// The CRTCs it can be on.
    pub crtcs: Vec<u32>,
    /// DRM format and modifier pairs (`IN_FORMATS`; without it, its
    /// formats with `DRM_FORMAT_MOD_INVALID`).
    pub layouts: Vec<(u32, u64)>,
}

/// The GPUs' primary nodes (`/dev/dri/card*`), in order.
///
/// # Errors
/// When `/dev/dri` cannot be read.
pub fn gpus() -> Result<Vec<PathBuf>, ProbeError> {
    let mut cards: Vec<PathBuf> = std::fs::read_dir("/dev/dri")
        .map_err(|e| err("/dev/dri", e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_prefix("card"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .collect();
    cards.sort();
    Ok(cards)
}

/// Read what the GPU at `path` (a primary node) drives, without master.
///
/// # Errors
/// When it cannot be opened or its resources read.
pub fn probe(path: &Path) -> Result<Gpu, ProbeError> {
    // Read and write, as DRM clients open it; std opens with O_CLOEXEC.
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| err(&path.display().to_string(), e))?;
    let card = Card(file);
    let driver = card
        .get_driver()
        .map(|d| d.name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let modifiers = card
        .get_driver_capability(DriverCapability::AddFB2Modifiers)
        .is_ok_and(|v| v == 1);
    let _ = card.set_client_capability(ClientCapability::UniversalPlanes, true);
    let atomic = card
        .set_client_capability(ClientCapability::Atomic, true)
        .is_ok();
    let resources = card.resource_handles().map_err(|e| err("resources", e))?;
    let crtcs = resources.crtcs().iter().map(|c| u32::from(*c)).collect();
    let connectors = resources
        .connectors()
        .iter()
        .filter_map(|c| connector_info(&card, &resources, *c))
        .collect();
    let planes = card
        .plane_handles()
        .map_err(|e| err("planes", e))?
        .into_iter()
        .filter_map(|p| plane_info(&card, &resources, p, modifiers))
        .collect();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let boot_vga = std::fs::read_to_string(format!("/sys/class/drm/{name}/device/boot_vga"))
        .is_ok_and(|s| s.trim() == "1");
    let render_node = DrmNode::from_path(path)
        .ok()
        .and_then(|n| n.node_with_type(NodeType::Render))
        .and_then(Result::ok)
        .map(|n| n.dev_id());
    Ok(Gpu {
        path: path.to_owned(),
        driver,
        boot_vga,
        render_node,
        atomic,
        modifiers,
        crtcs,
        connectors,
        planes,
    })
}

/// A connector's name as compositors write it: `DP-1`, `HDMI-A-2`.
#[must_use]
pub(super) fn connector_name(info: &connector::Info) -> String {
    format!("{}-{}", info.interface().as_str(), info.interface_id())
}

/// A mode as [`ModeInfo`].
#[must_use]
pub(super) fn mode_info(mode: &smithay::reexports::drm::control::Mode) -> ModeInfo {
    let flags = mode.flags();
    let interlaced = flags.contains(ModeFlags::INTERLACE);
    ModeInfo {
        size: mode.size(),
        refresh_mhz: refresh_mhz(
            mode.clock(),
            mode.hsync().2,
            mode.vsync().2,
            interlaced,
            flags.contains(ModeFlags::DBLSCAN),
            mode.vscan(),
        ),
        preferred: mode.mode_type().contains(ModeTypeFlags::PREFERRED),
        interlaced,
        name: mode.name().to_string_lossy().into_owned(),
    }
}

fn connector_info(
    card: &Card,
    resources: &ResourceHandles,
    handle: connector::Handle,
) -> Option<Connector> {
    // `false`: the modes the kernel has, without probing the monitor
    // again (which needs master anyway).
    let info = card.get_connector(handle, false).ok()?;
    let crtc = info
        .current_encoder()
        .and_then(|e| card.get_encoder(e).ok())
        .and_then(|e| e.crtc())
        .map(u32::from);
    let mut possible_crtcs = Vec::new();
    for e in info.encoders() {
        if let Ok(encoder) = card.get_encoder(*e) {
            for c in resources.filter_crtcs(encoder.possible_crtcs()) {
                let id = u32::from(c);
                if !possible_crtcs.contains(&id) {
                    possible_crtcs.push(id);
                }
            }
        }
    }
    Some(Connector {
        id: u32::from(handle),
        name: connector_name(&info),
        connected: info.state() == connector::State::Connected,
        size_mm: info.size(),
        modes: info.modes().iter().map(mode_info).collect(),
        crtc,
        possible_crtcs,
    })
}

/// The value of property `name` of `handle`, with its info.
fn property_of<T: smithay::reexports::drm::control::ResourceHandle>(
    card: &Card,
    handle: T,
    name: &str,
) -> Option<(property::Info, u64)> {
    let set = card.get_properties(handle).ok()?;
    let (ids, values) = set.as_props_and_values();
    ids.iter().zip(values).find_map(|(id, value)| {
        let info = card.get_property(*id).ok()?;
        (info.name().to_str() == Ok(name)).then_some((info, *value))
    })
}

fn plane_info(
    card: &Card,
    resources: &ResourceHandles,
    handle: plane::Handle,
    modifiers: bool,
) -> Option<Plane> {
    let info = card.get_plane(handle).ok()?;
    // DRM_PLANE_TYPE_OVERLAY 0, PRIMARY 1, CURSOR 2.
    let kind = match property_of(card, handle, "type").map(|(_, v)| v) {
        Some(1) => PlaneKind::Primary,
        Some(2) => PlaneKind::Cursor,
        _ => PlaneKind::Overlay,
    };
    let crtcs = resources
        .filter_crtcs(info.possible_crtcs())
        .into_iter()
        .map(u32::from)
        .collect();
    let in_formats = modifiers
        .then(|| property_of(card, handle, "IN_FORMATS"))
        .flatten()
        .and_then(|(prop, raw)| match prop.value_type().convert_value(raw) {
            property::Value::Blob(id) => card.get_property_blob(id).ok(),
            _ => None,
        })
        .and_then(|blob| parse_in_formats(&blob));
    let layouts =
        in_formats.unwrap_or_else(|| info.formats().iter().map(|f| (*f, MOD_INVALID)).collect());
    Some(Plane {
        id: u32::from(handle),
        kind,
        crtcs,
        layouts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On this machine, read-only: every GPU reads, and a connected
    /// monitor has modes and a primary plane with XRGB8888. Skipped
    /// without `/dev/dri` (a container, macOS CI is not Linux anyway).
    #[test]
    fn t18_the_probe_reads_this_machines_gpus_without_master() {
        let Ok(cards) = gpus() else {
            eprintln!("SKIPPING: no /dev/dri");
            return;
        };
        for card in cards {
            let gpu = match probe(&card) {
                Ok(gpu) => gpu,
                Err(e) => {
                    eprintln!("SKIPPING {}: {e}", card.display());
                    continue;
                }
            };
            eprintln!(
                "{}: {} connectors, {} planes, {} CRTCs",
                gpu.driver,
                gpu.connectors.len(),
                gpu.planes.len(),
                gpu.crtcs.len()
            );
            for c in gpu.connectors.iter().filter(|c| c.connected) {
                assert!(!c.modes.is_empty(), "{} has modes", c.name);
                let primary = gpu
                    .planes
                    .iter()
                    .filter(|p| p.kind == PlaneKind::Primary)
                    .any(|p| p.layouts.iter().any(|l| l.0 == super::super::XRGB8888));
                assert!(primary, "a primary plane takes XRGB8888");
            }
        }
    }
}
