// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! DMA-BUF import on Vulkan. See the crate docs.

use std::os::fd::OwnedFd;

use ash::vk;
use wgpu::hal::{self, api::Vulkan};

use crate::{ABGR8888, ARGB8888, XBGR8888, XRGB8888, makedev};

/// The DRM formats offered, how each is sampled, and whether its fourth
/// byte means nothing.
const FORMATS: [(u32, vk::Format, wgpu::TextureFormat, bool); 4] = [
    (
        ARGB8888,
        vk::Format::B8G8R8A8_UNORM,
        wgpu::TextureFormat::Bgra8Unorm,
        false,
    ),
    (
        XRGB8888,
        vk::Format::B8G8R8A8_UNORM,
        wgpu::TextureFormat::Bgra8Unorm,
        true,
    ),
    (
        ABGR8888,
        vk::Format::R8G8B8A8_UNORM,
        wgpu::TextureFormat::Rgba8Unorm,
        false,
    ),
    (
        XBGR8888,
        vk::Format::R8G8B8A8_UNORM,
        wgpu::TextureFormat::Rgba8Unorm,
        true,
    ),
];

/// A layout the device can import: a DRM format and modifier, and the
/// largest image of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// DRM format (`fourcc`).
    pub format: u32,
    /// DRM format modifier.
    pub modifier: u64,
    /// Largest width and height.
    pub max: (u32, u32),
}

/// What the device can import.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DmabufSupport {
    /// The device's render node (`dev_t`), the one clients should allocate
    /// on.
    pub render_node: u64,
    /// The layouts it imports to sample and copy from ([`import`]).
    pub layouts: Vec<Layout>,
    /// The layouts it imports to draw into and copy to
    /// ([`import_target`]): what scanout buffers may use. May be empty.
    pub targets: Vec<Layout>,
}

/// A single-plane DMA-BUF: a client's buffer, or a scanout buffer the
/// Floor lends Live to draw into.
#[derive(Debug)]
pub struct Dmabuf {
    /// The plane's file.
    pub fd: OwnedFd,
    /// DRM format.
    pub format: u32,
    /// DRM format modifier.
    pub modifier: u64,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Where the plane starts in the file.
    pub offset: u32,
    /// Bytes from one row to the next.
    pub stride: u32,
}

/// A DMA-BUF made a texture.
#[derive(Debug)]
pub struct Imported {
    /// The texture: it reads the client's memory; sampled and copied from.
    pub texture: wgpu::Texture,
    /// Its fourth channel means nothing: draw it opaque.
    pub opaque: bool,
}

/// Why a DMA-BUF was not imported.
#[derive(Debug)]
pub enum ImportError {
    /// The device is not Vulkan, or lacks the DMA-BUF feature.
    Unsupported,
    /// A format this crate does not offer.
    Format(u32),
    /// Empty, or larger than the device allows.
    Size(u32, u32),
    /// The plane is shorter than its offset, stride and height need, or
    /// its rows are shorter than its width.
    Short,
    /// The driver refused it.
    Driver(String),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportError::Unsupported => f.write_str("the device cannot import DMA-BUFs"),
            ImportError::Format(code) => write!(f, "format {code:#010x} is not offered"),
            ImportError::Size(w, h) => write!(f, "size {w}x{h} is out of range"),
            ImportError::Short => f.write_str("the plane is smaller than its layout says"),
            ImportError::Driver(e) => write!(f, "the driver refused it: {e}"),
        }
    }
}

impl std::error::Error for ImportError {}

/// What an imported image is made for: the Vulkan usages wgpu-hal makes
/// it with, and the format features its layout must have for them.
#[derive(Clone, Copy)]
struct Use {
    usage: vk::ImageUsageFlags,
    features: vk::FormatFeatureFlags,
}

/// A client's buffer: sampled and copied from ([`import`]; wgpu-hal maps
/// its usages to `SAMPLED` and `TRANSFER_SRC`).
const SAMPLED: Use = Use {
    usage: vk::ImageUsageFlags::from_raw(
        vk::ImageUsageFlags::SAMPLED.as_raw() | vk::ImageUsageFlags::TRANSFER_SRC.as_raw(),
    ),
    features: vk::FormatFeatureFlags::from_raw(
        vk::FormatFeatureFlags::SAMPLED_IMAGE.as_raw()
            | vk::FormatFeatureFlags::TRANSFER_SRC.as_raw(),
    ),
};

/// A render target ([`import_target`]; `COLOR_ATTACHMENT` and
/// `TRANSFER_DST`). The UI blends, so blending is needed too.
const TARGET: Use = Use {
    usage: vk::ImageUsageFlags::from_raw(
        vk::ImageUsageFlags::COLOR_ATTACHMENT.as_raw() | vk::ImageUsageFlags::TRANSFER_DST.as_raw(),
    ),
    features: vk::FormatFeatureFlags::from_raw(
        vk::FormatFeatureFlags::COLOR_ATTACHMENT.as_raw()
            | vk::FormatFeatureFlags::COLOR_ATTACHMENT_BLEND.as_raw()
            | vk::FormatFeatureFlags::TRANSFER_DST.as_raw(),
    ),
};

/// What `device` (made from `adapter`) can import, or `None` when it
/// cannot import DMA-BUFs at all.
#[must_use]
pub fn dmabuf_support(adapter: &wgpu::Adapter, device: &wgpu::Device) -> Option<DmabufSupport> {
    if !device
        .features()
        .contains(wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF)
    {
        return None;
    }
    // SAFETY: the hal adapter is only read (its instance and physical
    // device handles), and not kept past this function.
    let hal_adapter = unsafe { adapter.as_hal::<Vulkan>() }?;
    let instance = hal_adapter.shared_instance().raw_instance();
    let physical = hal_adapter.raw_physical_device();
    let render_node = render_node(instance, physical)?;
    let list = |what: Use| {
        let mut layouts = Vec::new();
        for (format, vk_format, _, _) in FORMATS {
            for (modifier, max) in modifiers(instance, physical, vk_format, what) {
                layouts.push(Layout {
                    format,
                    modifier,
                    max,
                });
            }
        }
        layouts
    };
    let layouts = list(SAMPLED);
    let targets = list(TARGET);
    (!layouts.is_empty()).then_some(DmabufSupport {
        render_node,
        layouts,
        targets,
    })
}

/// The render node of `physical`, from `VK_EXT_physical_device_drm`.
fn render_node(instance: &ash::Instance, physical: vk::PhysicalDevice) -> Option<u64> {
    // SAFETY: `physical` came from this instance.
    let extensions = unsafe { instance.enumerate_device_extension_properties(physical) }.ok()?;
    let has = extensions.iter().any(|e| {
        e.extension_name_as_c_str()
            .is_ok_and(|n| n == ash::ext::physical_device_drm::NAME)
    });
    if !has {
        return None;
    }
    let mut drm = vk::PhysicalDeviceDrmPropertiesEXT::default();
    let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut drm);
    // SAFETY: the extension is supported, so the chained struct is filled;
    // both live until the call returns.
    unsafe { instance.get_physical_device_properties2(physical, &mut properties) };
    let (major, minor) = (drm.render_major, drm.render_minor);
    (drm.has_render == vk::TRUE).then(|| {
        makedev(
            u64::try_from(major).unwrap_or(0),
            u64::try_from(minor).unwrap_or(0),
        )
    })
}

/// The single-plane modifiers of `format` that import as an image for
/// `what`, with the largest size of each.
fn modifiers(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    format: vk::Format,
    what: Use,
) -> Vec<(u64, (u32, u32))> {
    let mut list = vk::DrmFormatModifierPropertiesListEXT::default();
    let mut properties = vk::FormatProperties2::default().push_next(&mut list);
    // SAFETY: a count query: the list has no array yet.
    unsafe { instance.get_physical_device_format_properties2(physical, format, &mut properties) };
    let count = list.drm_format_modifier_count as usize;
    if count == 0 {
        return Vec::new();
    }
    let mut found = vec![vk::DrmFormatModifierPropertiesEXT::default(); count];
    let mut list = vk::DrmFormatModifierPropertiesListEXT::default()
        .drm_format_modifier_properties(&mut found);
    let mut properties = vk::FormatProperties2::default().push_next(&mut list);
    // SAFETY: the array holds `count` entries, as the first call said; it
    // and the structs outlive the call.
    unsafe { instance.get_physical_device_format_properties2(physical, format, &mut properties) };
    found
        .iter()
        .filter(|m| {
            m.drm_format_modifier_plane_count == 1
                && m.drm_format_modifier_tiling_features
                    .contains(what.features)
        })
        .filter_map(|m| {
            let modifier = m.drm_format_modifier;
            importable(instance, physical, format, modifier, what).map(|max| (modifier, max))
        })
        .collect()
}

/// Whether an image of `format` with `modifier` can be made from imported
/// DMA-BUF memory for `what`'s usages, and its largest size.
fn importable(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    format: vk::Format,
    modifier: u64,
    what: Use,
) -> Option<(u32, u32)> {
    let mut external = vk::PhysicalDeviceExternalImageFormatInfo::default()
        .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
    let mut layout = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
        .drm_format_modifier(modifier)
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    let info = vk::PhysicalDeviceImageFormatInfo2::default()
        .format(format)
        .ty(vk::ImageType::TYPE_2D)
        .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
        .usage(what.usage)
        .push_next(&mut external)
        .push_next(&mut layout);
    let mut external_out = vk::ExternalImageFormatProperties::default();
    let mut out = vk::ImageFormatProperties2::default().push_next(&mut external_out);
    // SAFETY: every struct in both chains lives until the call returns.
    let result =
        unsafe { instance.get_physical_device_image_format_properties2(physical, &info, &mut out) };
    result.ok()?;
    let max = out.image_format_properties.max_extent;
    let features = external_out
        .external_memory_properties
        .external_memory_features;
    features
        .contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE)
        .then_some((max.width, max.height))
}

/// Refuse a plane that cannot hold what its client says: rows of at least
/// the width (4 bytes a pixel, all the formats offered), `height` of them
/// from `offset`. A DMA-BUF's length is where seeking to its end lands.
/// The driver sizes the import from the image it makes; checked here, a
/// client cannot make it reach past its memory by lying about the layout.
/// (A tiled layout may need more than this; the driver checks the rest.)
fn check_length(buffer: &Dmabuf) -> Result<(), ImportError> {
    use std::io::{Seek, SeekFrom};
    let file = buffer.fd.try_clone().map_err(|_| ImportError::Short)?;
    let length = std::fs::File::from(file)
        .seek(SeekFrom::End(0))
        .map_err(|_| ImportError::Short)?;
    let stride = u64::from(buffer.stride);
    let need = u64::from(buffer.offset) + stride * u64::from(buffer.height);
    if stride < u64::from(buffer.width) * 4 || need > length {
        return Err(ImportError::Short);
    }
    Ok(())
}

/// Make `buffer` a texture of `device` with no copy. Its layout should be
/// one [`dmabuf_support`] offered in `layouts`; others may be refused.
///
/// # Errors
/// When the device cannot import, the format is not offered, the size is
/// out of range, or the driver refuses the buffer.
pub fn import(device: &wgpu::Device, buffer: Dmabuf) -> Result<Imported, ImportError> {
    let (texture, opaque) = import_as(device, buffer, Kind::Sampled)?;
    Ok(Imported { texture, opaque })
}

/// Make `buffer` a texture of `device` to draw into, with no copy: a
/// scanout buffer the Floor lends for Live to render a frame into. Its
/// layout should be one [`dmabuf_support`] offered in `targets`; others
/// may be refused. The texture's usages are `RENDER_ATTACHMENT` and
/// `COPY_DST`, its format the one the DRM format is drawn as
/// (`Bgra8Unorm` for ARGB and XRGB, `Rgba8Unorm` for ABGR and XBGR; an X
/// format's fourth channel is written and means nothing).
///
/// Its contents are taken as undefined: the first use must draw all of it
/// (a render pass that clears). The caller waits until its GPU work on
/// the texture is done before the buffer is shown (wgpu's
/// `on_submitted_work_done`); nothing else orders the display's reads
/// after the GPU's writes.
///
/// # Errors
/// As [`import`].
pub fn import_target(device: &wgpu::Device, buffer: Dmabuf) -> Result<wgpu::Texture, ImportError> {
    import_as(device, buffer, Kind::Target).map(|(texture, _)| texture)
}

/// What a buffer is imported for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A client's buffer, sampled and copied from.
    Sampled,
    /// A render target, drawn into and copied to.
    Target,
}

/// The import itself: checks, then wgpu-hal, then wgpu. The texture and
/// whether its fourth channel means nothing.
fn import_as(
    device: &wgpu::Device,
    buffer: Dmabuf,
    kind: Kind,
) -> Result<(wgpu::Texture, bool), ImportError> {
    if !device
        .features()
        .contains(wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF)
    {
        return Err(ImportError::Unsupported);
    }
    let (_, _, format, opaque) = FORMATS
        .iter()
        .find(|f| f.0 == buffer.format)
        .copied()
        .ok_or(ImportError::Format(buffer.format))?;
    let (width, height) = (buffer.width, buffer.height);
    let max = device.limits().max_texture_dimension_2d;
    if width == 0 || height == 0 || width > max || height > max {
        return Err(ImportError::Size(width, height));
    }
    check_length(&buffer)?;
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    // The hal usages (what the Vulkan image is made with), the wgpu ones
    // (the same, as wgpu names them), and the state wgpu takes the
    // texture to be in.
    let (label, hal_usage, usage, state) = match kind {
        Kind::Sampled => (
            "client dma-buf",
            wgpu::TextureUses::RESOURCE | wgpu::TextureUses::COPY_SRC,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
            wgpu::TextureUses::RESOURCE,
        ),
        Kind::Target => (
            "scanout dma-buf",
            wgpu::TextureUses::COLOR_TARGET | wgpu::TextureUses::COPY_DST,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST,
            wgpu::TextureUses::UNINITIALIZED,
        ),
    };
    let hal_desc = hal::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: hal_usage,
        memory_flags: hal::MemoryFlags::empty(),
        view_formats: Vec::new(),
    };
    let hal_texture = {
        // SAFETY: the hal device is used for one call and dropped before
        // the wgpu device is used again.
        let hal_device = unsafe { device.as_hal::<Vulkan>() }.ok_or(ImportError::Unsupported)?;
        // SAFETY: the device has the DMA-BUF feature (checked above); `fd`
        // is a DMA-BUF described with this format, modifier, offset and
        // stride, and the size is within the device's limits. A layout
        // that does not match its memory is refused by the driver (the
        // memory is sized from the image's requirements, and the plane
        // was checked to hold that much); the fd is taken on success and
        // closed on failure. The usages are plain color ones (no storage,
        // no depth), the same for both kinds.
        unsafe {
            hal_device.texture_from_dmabuf_fd(
                buffer.fd,
                &hal_desc,
                buffer.modifier,
                u64::from(buffer.stride),
                u64::from(buffer.offset),
            )
        }
        .map_err(|e| ImportError::Driver(e.to_string()))?
    };
    let desc = wgpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    };
    // SAFETY: the hal texture was made by this device's hal device with
    // the same size, format and usages as `desc`, and is handed over
    // whole. wgpu never clears a texture from hal. A client's buffer
    // holds the client's picture, so it is taken as already in the
    // sampled state: no transition from "undefined" throws the contents
    // away. A render target is taken as uninitialized: its first use
    // moves it from Vulkan's undefined layout, which may drop what it
    // held, and Live draws all of it then (`import_target`'s docs).
    // Vulkan's ownership rules are not followed (crate docs): the
    // layouts offered are single-plane, so uncompressed, and read and
    // written the same in any layout on the drivers this runs on.
    let texture = unsafe { device.create_texture_from_hal::<Vulkan>(hal_texture, &desc, state) };
    Ok((texture, opaque))
}
