// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How much memory clients' buffers live in (A77): what the Floor's
//! DMA-BUF budget is made from.
//!
//! Vulkan says it for every vendor (`vkGetPhysicalDeviceMemoryProperties`),
//! NVIDIA's driver included, which has no sysfs file for it the way
//! amdgpu has `mem_info_vram_total`.

use ash::vk;
use wgpu::hal::api::Vulkan;

/// A memory heap of a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Heap {
    /// Its size in bytes.
    size: u64,
    /// It is the device's own memory (video memory, or the carve-out of an
    /// integrated GPU).
    device_local: bool,
}

/// The memory clients' buffers live in, in bytes, or `None` when Vulkan
/// cannot say (another backend, or no heap).
///
/// A discrete GPU's is its largest device-local heap: its video memory (a
/// second, smaller device-local heap is the window the CPU can map, part
/// of the same memory). An integrated GPU's is its largest heap of any
/// kind: it draws in system memory it shares, and its device-local heap,
/// when it has one, is a small carve-out.
#[must_use]
pub fn graphics_memory(adapter: &wgpu::Adapter) -> Option<u64> {
    let integrated = adapter.get_info().device_type == wgpu::DeviceType::IntegratedGpu;
    // SAFETY: the hal adapter is only read (its instance and physical
    // device handles), and not kept past this function.
    let hal_adapter = unsafe { adapter.as_hal::<Vulkan>() }?;
    let instance = hal_adapter.shared_instance().raw_instance();
    let physical = hal_adapter.raw_physical_device();
    // SAFETY: `physical` came from this instance, which outlives the call.
    let properties = unsafe { instance.get_physical_device_memory_properties(physical) };
    let heaps: Vec<Heap> = properties
        .memory_heaps_as_slice()
        .iter()
        .map(|heap| Heap {
            size: heap.size,
            device_local: heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL),
        })
        .collect();
    clients_memory(&heaps, integrated)
}

/// See [`graphics_memory`].
fn clients_memory(heaps: &[Heap], integrated: bool) -> Option<u64> {
    heaps
        .iter()
        .filter(|heap| integrated || heap.device_local)
        .map(|heap| heap.size)
        .max()
        .filter(|&size| size > 0)
}

#[cfg(test)]
mod tests {
    use super::{Heap, clients_memory};

    const GIB: u64 = 1 << 30;

    fn heap(size: u64, device_local: bool) -> Heap {
        Heap { size, device_local }
    }

    #[test]
    fn a_discrete_gpu_counts_its_video_memory_once() {
        // An RTX card with resizable BAR: video memory, system memory, and
        // the window the CPU maps into video memory.
        let heaps = [
            heap(16 * GIB, true),
            heap(32 * GIB, false),
            heap(256 << 20, true),
        ];
        assert_eq!(clients_memory(&heaps, false), Some(16 * GIB));
    }

    #[test]
    fn an_integrated_gpu_counts_the_system_memory_it_shares() {
        // An AMD APU: a 512 MiB carve-out and the shared system memory.
        let heaps = [heap(512 << 20, true), heap(15 * GIB, false)];
        assert_eq!(clients_memory(&heaps, true), Some(15 * GIB));
    }

    #[test]
    fn no_heap_says_nothing() {
        assert_eq!(clients_memory(&[], false), None);
        assert_eq!(clients_memory(&[heap(8 * GIB, false)], false), None);
        assert_eq!(clients_memory(&[heap(0, true)], false), None);
    }
}
