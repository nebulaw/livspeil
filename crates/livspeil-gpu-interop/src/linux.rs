// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! DMA-BUF import on Vulkan. See the crate docs.

use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd};

use ash::vk;
use wgpu::hal::{self, api::Vulkan};

use crate::{ABGR8888, ARGB8888, MOD_LINEAR, XBGR8888, XRGB8888, makedev};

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

/// `DRM_FORMAT_NV12`: an 8-bit luma plane followed by an interleaved
/// 8-bit chroma plane at half the width and height.
pub const NV12: u32 = crate::fourcc(b"NV12");

/// A layout the device can import: a DRM format and modifier, and the
/// largest image of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// DRM format (`fourcc`).
    pub format: u32,
    /// DRM format modifier.
    pub modifier: u64,
    /// Number of DMA-BUF planes described by this layout.
    ///
    /// RGB layouts have one plane; the feature-gated linear NV12 path has two
    /// planes. Other multi-plane and auxiliary layouts remain unadvertised.
    pub planes: u8,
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

/// The two planes of a linear, non-disjoint NV12 DMA-BUF.
///
/// Vulkan's external-memory import takes ownership of one DMA-BUF file. The
/// two plane descriptors therefore carry offsets and strides, while both
/// planes must refer to the same underlying DMA-BUF object. Tiled and
/// disjoint multi-plane layouts remain outside this primitive until they have
/// a dedicated Vulkan binding path.
#[derive(Debug)]
pub struct Nv12Dmabuf {
    /// The luma plane's DMA-BUF file.
    pub y_fd: OwnedFd,
    /// The chroma plane's DMA-BUF file. It must identify the same DMA-BUF
    /// object as [`Self::y_fd`]; separate-memory/disjoint images are not
    /// accepted by this importer.
    pub uv_fd: OwnedFd,
    /// DRM format modifier. The current path accepts only linear storage.
    pub modifier: u64,
    /// Luma width and height in pixels.
    pub width: u32,
    /// Luma height in pixels.
    pub height: u32,
    /// Luma plane offset in bytes.
    pub y_offset: u32,
    /// Luma plane stride in bytes.
    pub y_stride: u32,
    /// Chroma plane offset in bytes.
    pub uv_offset: u32,
    /// Chroma plane stride in bytes.
    pub uv_stride: u32,
}

/// The pixel interpretation of an imported image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportedFormat {
    /// One of the four supported 8-bit RGB layouts.
    Rgb,
    /// Two-plane 8-bit YUV 4:2:0.
    Nv12,
}

/// A DMA-BUF made a texture.
#[derive(Debug)]
pub struct Imported {
    /// The texture: it reads the client's memory; sampled and copied from.
    pub texture: wgpu::Texture,
    /// Its fourth channel means nothing: draw it opaque.
    pub opaque: bool,
    /// The format-specific sampling contract for this image.
    pub format: ImportedFormat,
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
    /// The requested format needs a multi-plane importer that this device
    /// does not expose.
    Planes,
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportError::Unsupported => f.write_str("the device cannot import DMA-BUFs"),
            ImportError::Format(code) => write!(f, "format {code:#010x} is not offered"),
            ImportError::Size(w, h) => write!(f, "size {w}x{h} is out of range"),
            ImportError::Short => f.write_str("the plane is smaller than its layout says"),
            ImportError::Driver(e) => write!(f, "the driver refused it: {e}"),
            ImportError::Planes => f.write_str("the device cannot import this plane layout"),
        }
    }
}

impl std::error::Error for ImportError {}

/// Why an external-image ownership barrier could not be recorded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncError {
    /// The device or texture is not a Vulkan resource owned by this crate's
    /// supported external-memory path.
    Unsupported,
    /// The command encoder was not available for raw Vulkan recording.
    EncoderUnavailable,
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SyncError::Unsupported => {
                f.write_str("Vulkan external-image synchronization is unavailable")
            }
            SyncError::EncoderUnavailable => {
                f.write_str("the Vulkan command encoder could not be opened")
            }
        }
    }
}

impl std::error::Error for SyncError {}

/// The Vulkan layout state that an external session target has at the
/// ownership boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalTargetState {
    /// The target's contents may be discarded before its first render.
    Uninitialized,
    /// Live has rendered the target and left it in the color-attachment
    /// layout for the next acquire/release cycle.
    ColorAttachment,
}

/// The GPU operation that consumes an imported client image before it is
/// returned to the foreign queue family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExternalSampledUse {
    /// A fragment shader reads the image while composing the desktop.
    Fragment,
    /// A transfer command reads the image while taking a compositor-owned
    /// snapshot or cropped copy.
    Transfer,
}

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
            for (modifier, max) in modifiers(instance, physical, vk_format, what, 1) {
                layouts.push(Layout {
                    format,
                    modifier,
                    planes: 1,
                    max,
                });
            }
        }
        layouts
    };
    let layouts = list(SAMPLED);
    let targets = list(TARGET);
    let mut layouts = layouts;
    if device
        .features()
        .contains(wgpu::Features::TEXTURE_FORMAT_NV12)
    {
        for (modifier, max) in modifiers(
            instance,
            physical,
            vk::Format::G8_B8R8_2PLANE_420_UNORM,
            SAMPLED,
            2,
        ) {
            // The importer below intentionally has a single-file, linear
            // binding contract. Do not advertise a tiled multi-plane layout
            // until it has an equivalent explicit binding implementation.
            if modifier == MOD_LINEAR {
                layouts.push(Layout {
                    format: NV12,
                    modifier,
                    planes: 2,
                    max,
                });
            }
        }
    }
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

/// The modifiers of `format` with `plane_count` planes that import as an
/// image for `what`, with the largest size of each.
fn modifiers(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    format: vk::Format,
    what: Use,
    plane_count: u32,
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
            m.drm_format_modifier_plane_count == plane_count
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
    check_plane_length(
        &buffer.fd,
        buffer.offset,
        buffer.stride,
        buffer.width,
        buffer.height,
        4,
    )
}

/// Refuse a plane whose rows or end offset cannot fit in its DMA-BUF.
fn check_plane_length(
    fd: &OwnedFd,
    offset: u32,
    stride: u32,
    width: u32,
    height: u32,
    bytes_per_pixel: u64,
) -> Result<(), ImportError> {
    use std::io::{Seek, SeekFrom};
    let file = fd.try_clone().map_err(|_| ImportError::Short)?;
    let length = std::fs::File::from(file)
        .seek(SeekFrom::End(0))
        .map_err(|_| ImportError::Short)?;
    let row = u64::from(width)
        .checked_mul(bytes_per_pixel)
        .ok_or(ImportError::Short)?;
    let need = plane_end(offset, stride, height)?;
    if u64::from(stride) < row || need > length {
        return Err(ImportError::Short);
    }
    Ok(())
}

/// Return the exclusive end of a plane's strided storage range.
fn plane_end(offset: u32, stride: u32, height: u32) -> Result<u64, ImportError> {
    u64::from(offset)
        .checked_add(
            u64::from(stride)
                .checked_mul(u64::from(height))
                .ok_or(ImportError::Short)?,
        )
        .ok_or(ImportError::Short)
}

/// Make `buffer` a texture of `device` with no copy. Its layout should be
/// one [`dmabuf_support`] offered in `layouts`; others may be refused.
///
/// # Errors
/// When the device cannot import, the format is not offered, the size is
/// out of range, or the driver refuses the buffer.
pub fn import(device: &wgpu::Device, buffer: Dmabuf) -> Result<Imported, ImportError> {
    let (texture, opaque) = import_as(device, buffer, Kind::Sampled)?;
    Ok(Imported {
        texture,
        opaque,
        format: ImportedFormat::Rgb,
    })
}

/// Import a linear NV12 DMA-BUF as a multi-plane wgpu texture.
///
/// This path uses an explicit Vulkan image with two plane layouts and one
/// imported DMA-BUF allocation. The returned texture is sampled through
/// `Plane0` (`R8Unorm`) and `Plane1` (`Rg8Unorm`) views. It intentionally does
/// not expose transfer usage: snapshots must be made by rendering a YUV layer
/// into an RGBA compositor texture, not by copying an NV12 image directly.
pub fn import_nv12(device: &wgpu::Device, buffer: Nv12Dmabuf) -> Result<Imported, ImportError> {
    if !device.features().contains(
        wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF | wgpu::Features::TEXTURE_FORMAT_NV12,
    ) {
        return Err(ImportError::Unsupported);
    }
    if buffer.modifier != MOD_LINEAR {
        return Err(ImportError::Planes);
    }
    if !same_dma_buf(&buffer.y_fd, &buffer.uv_fd) {
        return Err(ImportError::Planes);
    }
    let max = device.limits().max_texture_dimension_2d;
    if buffer.width == 0 || buffer.height == 0 || buffer.width > max || buffer.height > max {
        return Err(ImportError::Size(buffer.width, buffer.height));
    }
    let uv_width = buffer.width.div_ceil(2);
    let uv_height = buffer.height.div_ceil(2);
    check_plane_length(
        &buffer.y_fd,
        buffer.y_offset,
        buffer.y_stride,
        buffer.width,
        buffer.height,
        1,
    )?;
    check_plane_length(
        &buffer.y_fd,
        buffer.uv_offset,
        buffer.uv_stride,
        uv_width,
        uv_height,
        2,
    )?;
    let y_end = plane_end(buffer.y_offset, buffer.y_stride, buffer.height)?;
    let uv_end = plane_end(buffer.uv_offset, buffer.uv_stride, uv_height)?;
    if u64::from(buffer.y_offset) < uv_end && u64::from(buffer.uv_offset) < y_end {
        return Err(ImportError::Planes);
    }
    let texture = import_nv12_texture(device, &buffer)?;
    Ok(Imported {
        texture,
        opaque: false,
        format: ImportedFormat::Nv12,
    })
}

/// Create the Vulkan multi-plane image used by [`import_nv12`].
fn import_nv12_texture(
    device: &wgpu::Device,
    buffer: &Nv12Dmabuf,
) -> Result<wgpu::Texture, ImportError> {
    // SAFETY: this source is only called after the Vulkan external-memory and
    // NV12 feature checks; the returned HAL device borrows `device`.
    let hal_device = unsafe { device.as_hal::<Vulkan>() }.ok_or(ImportError::Unsupported)?;
    let raw_device = hal_device.raw_device();
    let instance = hal_device.shared_instance().raw_instance();
    let physical = hal_device.raw_physical_device();
    let layouts = [
        vk::SubresourceLayout {
            offset: u64::from(buffer.y_offset),
            row_pitch: u64::from(buffer.y_stride),
            size: 0,
            array_pitch: 0,
            depth_pitch: 0,
        },
        vk::SubresourceLayout {
            offset: u64::from(buffer.uv_offset),
            row_pitch: u64::from(buffer.uv_stride),
            size: 0,
            array_pitch: 0,
            depth_pitch: 0,
        },
    ];
    let mut external = vk::ExternalMemoryImageCreateInfo::default()
        .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
    let mut modifier = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default()
        .drm_format_modifier(buffer.modifier)
        .plane_layouts(&layouts);
    let image_info = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(vk::Format::G8_B8R8_2PLANE_420_UNORM)
        .extent(vk::Extent3D {
            width: buffer.width,
            height: buffer.height,
            depth: 1,
        })
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
        .usage(vk::ImageUsageFlags::SAMPLED)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .initial_layout(vk::ImageLayout::UNDEFINED)
        .push_next(&mut external)
        .push_next(&mut modifier);
    // SAFETY: the create-info chains point to `layouts`, `external` and
    // `modifier`, all of which remain alive through the call.
    let image = unsafe { raw_device.create_image(&image_info, None) }
        .map_err(|e| ImportError::Driver(format!("cannot create NV12 image: {e}")))?;
    // SAFETY: `image` was created by this live device and is not destroyed
    // until all Vulkan operations using its requirements have completed.
    let requirements = unsafe { raw_device.get_image_memory_requirements(image) };
    let external_fd = ash::khr::external_memory_fd::Device::new(instance, raw_device);
    let fd = buffer.y_fd.try_clone().map_err(|_| {
        destroy_image(raw_device, image);
        ImportError::Short
    })?;
    let fd_raw = fd.into_raw_fd();
    let mut fd_properties = vk::MemoryFdPropertiesKHR::default();
    // SAFETY: `fd_raw` is an owned duplicate of the caller's DMA-BUF and the
    // output struct is valid for the duration of this Vulkan call.
    if let Err(error) = unsafe {
        external_fd.get_memory_fd_properties(
            vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT,
            fd_raw,
            &mut fd_properties,
        )
    } {
        close_import_fd(fd_raw);
        destroy_image(raw_device, image);
        return Err(ImportError::Driver(format!(
            "cannot inspect NV12 DMA-BUF memory: {error}"
        )));
    }
    // SAFETY: `physical` belongs to the HAL instance that owns `raw_device`.
    let memory_type_index = unsafe { instance.get_physical_device_memory_properties(physical) }
        .memory_types_as_slice()
        .iter()
        .enumerate()
        .find_map(|(index, _memory)| {
            let bit = 1u32.checked_shl(u32::try_from(index).ok()?)?;
            (requirements.memory_type_bits & fd_properties.memory_type_bits & bit != 0)
                .then_some(index as u32)
        });
    let Some(memory_type_index) = memory_type_index else {
        close_import_fd(fd_raw);
        destroy_image(raw_device, image);
        return Err(ImportError::Driver(
            "no compatible NV12 DMA-BUF memory type".to_owned(),
        ));
    };
    let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
    let mut import = vk::ImportMemoryFdInfoKHR::default()
        .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT)
        .fd(fd_raw);
    let allocation = vk::MemoryAllocateInfo::default()
        .allocation_size(requirements.size)
        .memory_type_index(memory_type_index)
        .push_next(&mut import)
        .push_next(&mut dedicated);
    // SAFETY: the allocation chain and imported fd are valid for this device;
    // Vulkan consumes the fd only on successful allocation.
    let memory = match unsafe { raw_device.allocate_memory(&allocation, None) } {
        Ok(memory) => memory,
        Err(error) => {
            close_import_fd(fd_raw);
            destroy_image(raw_device, image);
            return Err(ImportError::Driver(format!(
                "cannot import NV12 DMA-BUF memory: {error}"
            )));
        }
    };
    // SAFETY: `image` and `memory` were created by the same device and the
    // allocation satisfies the image's memory requirements.
    if let Err(error) = unsafe { raw_device.bind_image_memory(image, memory, 0) } {
        free_memory_and_image(raw_device, memory, image);
        return Err(ImportError::Driver(format!(
            "cannot bind NV12 DMA-BUF memory: {error}"
        )));
    }
    let size = wgpu::Extent3d {
        width: buffer.width,
        height: buffer.height,
        depth_or_array_layers: 1,
    };
    let hal_desc = hal::TextureDescriptor {
        label: Some("client NV12 dma-buf"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::NV12,
        usage: wgpu::TextureUses::RESOURCE,
        memory_flags: hal::MemoryFlags::empty(),
        view_formats: Vec::new(),
    };
    // SAFETY: the raw image and dedicated memory were created by this HAL
    // device with descriptors matching `hal_desc`; ownership is transferred
    // to the returned HAL texture.
    let hal_texture = unsafe {
        hal_device.texture_from_raw(
            image,
            &hal_desc,
            None,
            hal::vulkan::TextureMemory::Dedicated(memory),
        )
    };
    let desc = wgpu::TextureDescriptor {
        label: Some("client NV12 dma-buf"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::NV12,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    };
    // SAFETY: `hal_texture` came from this device and matches `desc` exactly;
    // wgpu takes ownership of the wrapped HAL texture.
    Ok(unsafe {
        device.create_texture_from_hal::<Vulkan>(hal_texture, &desc, wgpu::TextureUses::RESOURCE)
    })
}

/// Compare the stable device/inode identity of two DMA-BUF descriptors
/// without trusting client-provided plane ordering or silently ignoring a
/// separate chroma allocation.
fn same_dma_buf(a: &OwnedFd, b: &OwnedFd) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(a) = a.try_clone().map(std::fs::File::from) else {
        return false;
    };
    let Ok(b) = b.try_clone().map(std::fs::File::from) else {
        return false;
    };
    let (Ok(a), Ok(b)) = (a.metadata(), b.metadata()) else {
        return false;
    };
    a.dev() == b.dev() && a.ino() == b.ino()
}

fn close_import_fd(fd: i32) {
    // SAFETY: callers pass an fd that is still owned by this import path and
    // has not been consumed by Vulkan after an operation failed.
    drop(unsafe { OwnedFd::from_raw_fd(fd) });
}

fn destroy_image(device: &ash::Device, image: vk::Image) {
    // SAFETY: `image` was created by `device` and has no bound memory or
    // outstanding use at each cleanup call site.
    unsafe { device.destroy_image(image, None) };
}

fn free_memory_and_image(device: &ash::Device, memory: vk::DeviceMemory, image: vk::Image) {
    // SAFETY: both handles belong to `device`, and the image is no longer
    // bound to a live allocation after the failed bind.
    unsafe { device.free_memory(memory, None) };
    destroy_image(device, image);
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

/// Record acquisition of a scanout image from the foreign queue family.
///
/// The returned command buffer must be submitted before any rendering command
/// that uses `texture`. The image is imported with an undefined initial
/// contents contract, so acquisition preserves no pixels and leaves wgpu's
/// initial state tracker at `UNINITIALIZED`.
pub fn acquire_target(
    device: &wgpu::Device,
    texture: &wgpu::Texture,
    state: ExternalTargetState,
) -> Result<wgpu::CommandBuffer, SyncError> {
    ownership_barrier(device, texture, Ownership::Acquire { state })
}

/// Record release of a rendered scanout image to the foreign queue family.
///
/// The returned command buffer must be submitted after all rendering commands
/// for `texture` and before the buffer is handed to the display. The display
/// must not read the buffer until that submission has completed; the session
/// host's completion callback provides that ordering. `state` identifies the
/// layout at the boundary; `Uninitialized` is used only when a draw callback
/// failed before it established the color-attachment layout, and intentionally
/// discards the target contents.
pub fn release_target(
    device: &wgpu::Device,
    texture: &wgpu::Texture,
    state: ExternalTargetState,
) -> Result<wgpu::CommandBuffer, SyncError> {
    ownership_barrier(device, texture, Ownership::Release { state })
}

/// Record acquisition of a client image from the foreign queue family.
pub fn acquire_sampled(
    device: &wgpu::Device,
    texture: &wgpu::Texture,
    usage: ExternalSampledUse,
) -> Result<wgpu::CommandBuffer, SyncError> {
    ownership_barrier(device, texture, Ownership::AcquireSampled { usage })
}

/// Record release of a client image to the foreign queue family.
///
/// The image is left in the stable sampled layout at the boundary so a later
/// acquire can choose either fragment sampling or a transfer read.
pub fn release_sampled(
    device: &wgpu::Device,
    texture: &wgpu::Texture,
    usage: ExternalSampledUse,
) -> Result<wgpu::CommandBuffer, SyncError> {
    ownership_barrier(device, texture, Ownership::ReleaseSampled { usage })
}

#[derive(Clone, Copy)]
enum Ownership {
    Acquire { state: ExternalTargetState },
    Release { state: ExternalTargetState },
    AcquireSampled { usage: ExternalSampledUse },
    ReleaseSampled { usage: ExternalSampledUse },
}

/// Build one raw Vulkan queue-family ownership transfer. wgpu 30 exposes the
/// raw HAL encoder but not its later `QueueFamilyOwnershipTransfer` helper,
/// so this is intentionally the only place where the external image barrier
/// is assembled. The command buffer contains no wgpu commands and can be
/// submitted adjacent to ordinary wgpu command buffers on the same queue.
fn ownership_barrier(
    device: &wgpu::Device,
    texture: &wgpu::Texture,
    ownership: Ownership,
) -> Result<wgpu::CommandBuffer, SyncError> {
    if !device
        .features()
        .contains(wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF)
    {
        return Err(SyncError::Unsupported);
    }
    let (image, family, raw_device) = {
        // SAFETY: the feature check above restricts this path to the Vulkan
        // external-memory device created by this crate's caller.
        let hal_device = unsafe { device.as_hal::<Vulkan>() }.ok_or(SyncError::Unsupported)?;
        // SAFETY: the texture is handed to us by the same wgpu device and is
        // kept alive through command recording by the caller.
        let hal_texture = unsafe { texture.as_hal::<Vulkan>() }.ok_or(SyncError::Unsupported)?;
        // SAFETY: both HAL guards keep their underlying handles alive while
        // the values are copied. The wgpu Device and Texture borrows below
        // keep those resources alive after the guards are released.
        let image = unsafe { hal_texture.raw_handle() };
        let family = hal_device.queue_family_index();
        let raw_device = hal_device.raw_device() as *const ash::Device;
        (image, family, raw_device)
    };
    let (src_family, dst_family, src_stage, dst_stage, src_access, dst_access) = match ownership {
        Ownership::Acquire { .. } => (
            vk::QUEUE_FAMILY_FOREIGN_EXT,
            family,
            vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
            vk::AccessFlags::empty(),
            vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
        ),
        Ownership::Release { .. } => (
            family,
            vk::QUEUE_FAMILY_FOREIGN_EXT,
            vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
            vk::PipelineStageFlags::BOTTOM_OF_PIPE,
            vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
            vk::AccessFlags::empty(),
        ),
        Ownership::AcquireSampled { usage } => (
            vk::QUEUE_FAMILY_FOREIGN_EXT,
            family,
            vk::PipelineStageFlags::TOP_OF_PIPE,
            sampled_stage(usage),
            vk::AccessFlags::empty(),
            sampled_access(usage),
        ),
        Ownership::ReleaseSampled { usage } => (
            family,
            vk::QUEUE_FAMILY_FOREIGN_EXT,
            sampled_stage(usage),
            vk::PipelineStageFlags::BOTTOM_OF_PIPE,
            sampled_access(usage),
            vk::AccessFlags::empty(),
        ),
    };
    let (old_layout, new_layout) = match ownership {
        Ownership::Acquire {
            state: ExternalTargetState::ColorAttachment,
        }
        | Ownership::Release {
            state: ExternalTargetState::ColorAttachment,
        } => (
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
        ),
        Ownership::Acquire { .. } | Ownership::Release { .. } => {
            (vk::ImageLayout::UNDEFINED, vk::ImageLayout::UNDEFINED)
        }
        Ownership::AcquireSampled { usage } => (
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            sampled_layout(usage),
        ),
        Ownership::ReleaseSampled { usage } => (
            sampled_layout(usage),
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        ),
    };
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("dma-buf foreign ownership"),
    });
    let mut recorded = false;
    let mut record = |hal_encoder: Option<&mut hal::vulkan::CommandEncoder>| {
        let Some(hal_encoder) = hal_encoder else {
            return;
        };
        let command = {
            // SAFETY: the raw encoder is active for the duration of this
            // callback and wgpu retains ownership of the command buffer.
            unsafe { hal_encoder.raw_handle() }
        };
        let barrier = vk::ImageMemoryBarrier::default()
            .src_access_mask(src_access)
            .dst_access_mask(dst_access)
            .old_layout(old_layout)
            .new_layout(new_layout)
            .src_queue_family_index(src_family)
            .dst_queue_family_index(dst_family)
            .image(image)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            });
        // SAFETY: the barrier references the live imported image and the
        // active command buffer; the raw device pointer was copied from
        // the live wgpu device before the command-encoder lock was taken.
        let raw_device = unsafe { &*raw_device };
        // SAFETY: all handles belong to this HAL device and the command
        // buffer is active for the duration of the callback.
        unsafe {
            raw_device.cmd_pipeline_barrier(
                command,
                src_stage,
                dst_stage,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                std::slice::from_ref(&barrier),
            );
        }
        recorded = true;
    };
    // SAFETY: the encoder is used exclusively through the raw HAL callback;
    // the callback records one barrier and never ends or destroys it.
    unsafe { encoder.as_hal_mut::<Vulkan, _, _>(&mut record) };
    if !recorded {
        return Err(SyncError::EncoderUnavailable);
    }
    Ok(encoder.finish())
}

fn sampled_stage(usage: ExternalSampledUse) -> vk::PipelineStageFlags {
    match usage {
        ExternalSampledUse::Fragment => vk::PipelineStageFlags::FRAGMENT_SHADER,
        ExternalSampledUse::Transfer => vk::PipelineStageFlags::TRANSFER,
    }
}

fn sampled_access(usage: ExternalSampledUse) -> vk::AccessFlags {
    match usage {
        ExternalSampledUse::Fragment => vk::AccessFlags::SHADER_READ,
        ExternalSampledUse::Transfer => vk::AccessFlags::TRANSFER_READ,
    }
}

fn sampled_layout(usage: ExternalSampledUse) -> vk::ImageLayout {
    match usage {
        ExternalSampledUse::Fragment => vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        ExternalSampledUse::Transfer => vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dma_buf_identity_accepts_duplicates_and_rejects_other_files() {
        let y: OwnedFd = std::fs::File::open("/dev/null").expect("/dev/null").into();
        let duplicate = y.try_clone().expect("duplicate fd");
        let other: OwnedFd = std::fs::File::open("/dev/zero").expect("/dev/zero").into();
        assert!(same_dma_buf(&y, &duplicate));
        assert!(!same_dma_buf(&y, &other));
    }

    #[test]
    fn sampled_external_states_match_the_gpu_operations() {
        assert_eq!(
            sampled_stage(ExternalSampledUse::Fragment),
            vk::PipelineStageFlags::FRAGMENT_SHADER
        );
        assert_eq!(
            sampled_access(ExternalSampledUse::Fragment),
            vk::AccessFlags::SHADER_READ
        );
        assert_eq!(
            sampled_layout(ExternalSampledUse::Fragment),
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL
        );
        assert_eq!(
            sampled_stage(ExternalSampledUse::Transfer),
            vk::PipelineStageFlags::TRANSFER
        );
        assert_eq!(
            sampled_access(ExternalSampledUse::Transfer),
            vk::AccessFlags::TRANSFER_READ
        );
        assert_eq!(
            sampled_layout(ExternalSampledUse::Transfer),
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL
        );
    }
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
