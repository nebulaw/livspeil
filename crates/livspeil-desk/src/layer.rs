// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Layers: the ordered stack surfaces are shown in (desk spec, section 4).

use crate::id::SurfaceId;

/// A layer, stable for the life of the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LayerId(pub(crate) u32);

/// Who may put surfaces in a layer, and how they are placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LayerKind {
    /// The desktop's backdrop.
    Background,
    /// Application windows, placed by the workspace's layout.
    Windows,
    /// Menubar, launcher and panels, anchored to edges.
    Shell,
    /// Notifications and transient system UI.
    Overlay,
    /// Anything an author adds.
    User,
}

/// One layer of the stack, and its surfaces from back to front.
#[derive(Clone, Debug)]
pub struct Layer {
    pub(crate) id: LayerId,
    pub(crate) name: String,
    pub(crate) kind: LayerKind,
    pub(crate) surfaces: Vec<SurfaceId>,
}

impl Layer {
    pub(crate) fn new(id: LayerId, name: &str, kind: LayerKind) -> Self {
        Layer {
            id,
            name: name.to_owned(),
            kind,
            surfaces: Vec::new(),
        }
    }

    /// Its id.
    #[must_use]
    pub fn id(&self) -> LayerId {
        self.id
    }

    /// Its name, unique in the stack.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// What it holds.
    #[must_use]
    pub fn kind(&self) -> LayerKind {
        self.kind
    }

    /// Its surfaces, from back to front.
    #[must_use]
    pub fn surfaces(&self) -> &[SurfaceId] {
        &self.surfaces
    }

    /// Move `surface` to the front of this layer. Returns whether it is in
    /// the layer.
    pub(crate) fn raise(&mut self, surface: SurfaceId) -> bool {
        let Some(i) = self.surfaces.iter().position(|&s| s == surface) else {
            return false;
        };
        let s = self.surfaces.remove(i);
        self.surfaces.push(s);
        true
    }

    /// Move `surface` to the back of this layer. Returns whether it is in
    /// the layer.
    pub(crate) fn lower(&mut self, surface: SurfaceId) -> bool {
        let Some(i) = self.surfaces.iter().position(|&s| s == surface) else {
            return false;
        };
        let s = self.surfaces.remove(i);
        self.surfaces.insert(0, s);
        true
    }

    pub(crate) fn remove(&mut self, surface: SurfaceId) {
        self.surfaces.retain(|&s| s != surface);
    }
}

/// The default stack, from back to front: background, windows, shell,
/// overlay.
pub(crate) fn default_stack() -> Vec<Layer> {
    [
        ("background", LayerKind::Background),
        ("windows", LayerKind::Windows),
        ("shell", LayerKind::Shell),
        ("overlay", LayerKind::Overlay),
    ]
    .into_iter()
    .zip(0..)
    .map(|((name, kind), i)| Layer::new(LayerId(i), name, kind))
    .collect()
}
