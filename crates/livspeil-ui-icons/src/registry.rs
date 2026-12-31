// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The embedded icon set, by name: Boxicons by style (`basic/bx-lock`,
//! `filled/bx-lock`, `brands/bx-...`; `assets/icons/boxicons-core` holds
//! the whole set, only the names here are embedded) and Livspeil's own
//! (`lv-`). Names stay sorted.

macro_rules! icons {
    ($($dir:literal: [$($name:literal),* $(,)?]),* $(,)?) => {
        /// `(name, SVG source)`, sorted by name.
        const ICONS: &[(&str, &str)] = &[$($((
            $name,
            include_str!(concat!("../../../assets/icons/", $dir, "/", $name, ".svg")),
        ),)*)*];
    };
}

icons![
    // Boxicons core, by style; toggles show the outline (`basic/`) off
    // and the filled icon on.
    "boxicons-core": [
        "basic/bx-accessibility",
        "basic/bx-battery",
        "basic/bx-bell",
        "basic/bx-bluetooth",
        "basic/bx-border-outer",
        "basic/bx-chevron-left",
        "basic/bx-chevron-right",
        "basic/bx-cursor-click",
        "basic/bx-desktop",
        "basic/bx-dock-bottom",
        "basic/bx-eye-slash",
        "basic/bx-image",
        "basic/bx-info-circle",
        "basic/bx-keyboard",
        "basic/bx-layout",
        "basic/bx-lock",
        "basic/bx-lock-keyhole",
        "basic/bx-minus",
        "basic/bx-mouse",
        "basic/bx-palette",
        "basic/bx-pin",
        "basic/bx-plus",
        "basic/bx-rotate-ccw",
        "basic/bx-search",
        "basic/bx-tag",
        "basic/bx-user",
        "basic/bx-volume-full",
        "basic/bx-wifi",
        "basic/bx-wind",
        "basic/bx-window",
        "basic/bx-x",
        "basic/bx-x-circle",
        "filled/bx-alert-octagon",
        "filled/bx-alert-triangle",
        "filled/bx-arrow-up-circle",
        "filled/bx-bar-chart-big",
        "filled/bx-bell",
        "filled/bx-bell-ring",
        "filled/bx-blob",
        "filled/bx-blocks",
        "filled/bx-bolt-alt",
        "filled/bx-book-content",
        "filled/bx-bookmark-alt",
        "filled/bx-bookmarks",
        "filled/bx-border-outer",
        "filled/bx-brick",
        "filled/bx-brush-sparkles",
        "filled/bx-bullseye",
        "filled/bx-check-circle",
        "filled/bx-circuit-board",
        "filled/bx-clover",
        "filled/bx-cognition",
        "filled/bx-columns-4",
        "filled/bx-copy",
        "filled/bx-core",
        "filled/bx-cursor-click",
        "filled/bx-dock-bottom-arrow",
        "filled/bx-dock-left-arrow",
        "filled/bx-dock-right-arrow",
        "filled/bx-enter",
        "filled/bx-envelope",
        "filled/bx-eye-slash",
        "filled/bx-file-cog",
        "filled/bx-fire-alt",
        "filled/bx-flag",
        "filled/bx-flower",
        "filled/bx-folder",
        "filled/bx-gear",
        "filled/bx-grid-plus",
        "filled/bx-groceries",
        "filled/bx-group-alt",
        "filled/bx-heart",
        "filled/bx-home-alt-2",
        "filled/bx-image",
        "filled/bx-inbox",
        "filled/bx-info-circle",
        "filled/bx-keyboard",
        "filled/bx-layers",
        "filled/bx-layers-down-left",
        "filled/bx-layout",
        "filled/bx-lock",
        "filled/bx-medical-flask",
        "filled/bx-message-circle-dots-2",
        "filled/bx-message-circle-notification",
        "filled/bx-meteor",
        "filled/bx-path",
        "filled/bx-pencil-sparkles",
        "filled/bx-pin",
        "filled/bx-route",
        "filled/bx-scribble",
        "filled/bx-sidebar-right",
        "filled/bx-sparkles-alt",
        "filled/bx-star",
        "filled/bx-tag",
        "filled/bx-task",
        "filled/bx-ticket",
        "filled/bx-ticket-star",
        "filled/bx-unlink",
        "filled/bx-window",
        "filled/bx-windows",
    ],
    // Livspeil's marks: the clover of the dock and the manta (Glide, and
    // Belly with its four dots); and Live's pointer on the seat, the edge drawn
    // dark, the arrow light inside it.
    "livspeil": [
        "lv-clover",
        "lv-manta",
        "lv-manta-belly",
        "lv-pointer",
        "lv-pointer-edge",
    ],
];

/// An icon of the embedded set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IconId(u16);

impl IconId {
    /// The icon with this name (`filled/bx-copy`, `lv-pointer`), or `None` if the
    /// set has no such icon.
    #[must_use]
    pub fn from_name(name: &str) -> Option<IconId> {
        let at = ICONS.binary_search_by(|(n, _)| (*n).cmp(name)).ok()?;
        u16::try_from(at).ok().map(IconId)
    }

    /// Every icon, sorted by name.
    pub fn all() -> impl ExactSizeIterator<Item = IconId> {
        (0..ICONS.len() as u16).map(IconId)
    }

    /// The name (`bx-copy`).
    #[must_use]
    pub fn name(self) -> &'static str {
        ICONS[usize::from(self.0)].0
    }

    /// The SVG source.
    #[must_use]
    pub fn svg(self) -> &'static str {
        ICONS[usize::from(self.0)].1
    }

    /// Position in [`IconId::all`]; a compact cache key.
    #[must_use]
    pub fn index(self) -> u16 {
        self.0
    }
}
