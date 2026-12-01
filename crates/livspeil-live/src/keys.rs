// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop's keys (desk spec, section 8). `mod` is Option on macOS,
//! where Cmd belongs to the system, and Super elsewhere (D82).

use livspeil_ui_core::{Keymap, Keystroke};

/// Fill the focused window, or restore it.
pub(crate) const FILL: &str = "desk.fill";
/// Close the focused window.
pub(crate) const CLOSE: &str = "desk.close";

/// The desktop modifier, as `keymap.toml` writes it.
const MOD: &str = if cfg!(target_os = "macos") {
    "alt"
} else {
    "super"
};

/// The desktop's bindings.
pub(crate) fn keymap() -> Keymap {
    let mut km = Keymap::default();
    for (key, action) in [("f", FILL), ("q", CLOSE)] {
        if let Ok(k) = Keystroke::parse(&format!("{MOD}-{key}")) {
            km.bind(k, action, None);
        }
    }
    km
}
