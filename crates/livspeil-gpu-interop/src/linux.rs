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
    /// Number of DMA-BUF planes described by this layout.
    ///
    /// The current wgpu-hal import path reports only single-plane layouts;
    /// retaining the count here makes the capability boundary explicit for a
    /// later format-aware multi-plane importer.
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
            for (modifier, max) in modifiers(instance, physical, vk_format, what) {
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
