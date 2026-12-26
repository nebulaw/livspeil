// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Handles the desktop hands out, and the store behind them.
//!
//! A handle is an index and a generation. Removing an entry bumps the
//! generation of its slot, so an old handle never names the entry that
//! reuses the slot. Handles cannot be made outside this crate.

use serde::{Deserialize, Serialize};
use std::fmt;

/// A handle: its slot and the generation it was given in.
pub(crate) trait Handle: Copy {
    fn parts(self) -> (u32, u32);
    fn from_parts(index: u32, generation: u32) -> Self;
}

macro_rules! handle {
    ($(#[$doc:meta])* $name:ident, $prefix:literal) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub struct $name {
            index: u32,
            generation: u32,
        }

        impl Handle for $name {
            fn parts(self) -> (u32, u32) {
                (self.index, self.generation)
            }

            fn from_parts(index: u32, generation: u32) -> Self {
                $name { index, generation }
            }
        }

        impl $name {
            /// One number for the handle (generation, then slot), stable
            /// while it lives: how inspections name it.
            #[must_use]
            pub fn bits(self) -> u64 {
                (u64::from(self.generation) << 32) | u64::from(self.index)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!($prefix, "{}v{}"), self.index, self.generation)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Debug::fmt(self, f)
            }
        }
    };
}

handle!(
    /// A client: a program that shows surfaces on the desktop.
    ClientId,
    "client"
);
handle!(
    /// A surface: a window, and later a Shell panel or a popup.
    SurfaceId,
    "surface"
);

struct Slot<T> {
    generation: u32,
    value: Option<T>,
}

/// Entries named by generation-counted handles.
pub(crate) struct Slab<H, T> {
    slots: Vec<Slot<T>>,
    free: Vec<u32>,
    len: usize,
    marker: std::marker::PhantomData<H>,
}

impl<H: Handle, T> Default for Slab<H, T> {
    fn default() -> Self {
        Slab {
            slots: Vec::new(),
            free: Vec::new(),
            len: 0,
            marker: std::marker::PhantomData,
        }
    }
}

impl<H: Handle, T> Slab<H, T> {
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// Store `value`, or `None` when every slot index is used.
    pub(crate) fn insert(&mut self, value: T) -> Option<H> {
        self.insert_with(|_| value)
    }

    /// Store the value `make` builds from its own handle.
    pub(crate) fn insert_with(&mut self, make: impl FnOnce(H) -> T) -> Option<H> {
        let index = match self.free.pop() {
            Some(i) => i,
            None => {
                let i = u32::try_from(self.slots.len()).ok()?;
                self.slots.push(Slot {
                    generation: 0,
                    value: None,
                });
                i
            }
        };
        let slot = self.slots.get_mut(index as usize)?;
        let handle = H::from_parts(index, slot.generation);
        slot.value = Some(make(handle));
        self.len += 1;
        Some(handle)
    }

    pub(crate) fn get(&self, handle: H) -> Option<&T> {
        let (index, generation) = handle.parts();
        let slot = self.slots.get(index as usize)?;
        (slot.generation == generation)
            .then_some(slot.value.as_ref())
            .flatten()
    }

    pub(crate) fn get_mut(&mut self, handle: H) -> Option<&mut T> {
        let (index, generation) = handle.parts();
        let slot = self.slots.get_mut(index as usize)?;
        (slot.generation == generation)
            .then_some(slot.value.as_mut())
            .flatten()
    }

    pub(crate) fn remove(&mut self, handle: H) -> Option<T> {
        let (index, generation) = handle.parts();
        let slot = self.slots.get_mut(index as usize)?;
        if slot.generation != generation {
            return None;
        }
        let value = slot.value.take()?;
        self.len -= 1;
        // A slot whose generation would wrap is retired, so no handle is
        // ever valid twice.
        if let Some(next) = slot.generation.checked_add(1) {
            slot.generation = next;
            self.free.push(index);
        }
        Some(value)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (H, &T)> {
        self.slots.iter().enumerate().filter_map(|(i, slot)| {
            let index = u32::try_from(i).ok()?;
            Some((H::from_parts(index, slot.generation), slot.value.as_ref()?))
        })
    }
}
