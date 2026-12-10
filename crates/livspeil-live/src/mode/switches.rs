// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Debug mode's switches (A28j): each changes one behaviour, to bisect
//! a bug, is logged when it changes, and is off again when the mode closes.
//! A host offers the switches it implements ([`Switches::offer`]); the
//! panel shows only those, and the host reads them where the behaviour is
//! decided ([`Switches::is_on`]).

use std::cell::Cell;
use std::rc::Rc;

/// One behaviour the Debug mode can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    /// Never show an app's buffer on the screen as it is: always compose.
    NoScanout,
    /// Tint what each frame redraws.
    ShowDamage,
    /// Motion at a fifth of its speed.
    SlowMotion,
}

impl Switch {
    /// Every switch, in the panel's order.
    pub const ALL: [Switch; 3] = [Switch::NoScanout, Switch::ShowDamage, Switch::SlowMotion];

    /// Its label in the panel.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Switch::NoScanout => "No scanout",
            Switch::ShowDamage => "Show damage",
            Switch::SlowMotion => "Slow motion",
        }
    }

    fn bit(self) -> u8 {
        match self {
            Switch::NoScanout => 1,
            Switch::ShowDamage => 2,
            Switch::SlowMotion => 4,
        }
    }
}

/// The switches offered and on: cheap to clone, shared by the mode and the
/// hosts.
#[derive(Clone, Debug, Default)]
pub struct Switches {
    offered: Rc<Cell<u8>>,
    on: Rc<Cell<u8>>,
}

impl Switches {
    /// The host implements `switch`: the panel shows it.
    pub fn offer(&self, switch: Switch) {
        self.offered.set(self.offered.get() | switch.bit());
    }

    /// Whether `switch` is offered.
    #[must_use]
    pub fn offered(&self, switch: Switch) -> bool {
        self.offered.get() & switch.bit() != 0
    }

    /// Whether `switch` is on.
    #[must_use]
    pub fn is_on(&self, switch: Switch) -> bool {
        self.on.get() & switch.bit() != 0
    }

    /// Turn `switch` on or off; logged when it changes. A switch not
    /// offered stays off.
    pub fn set(&self, switch: Switch, on: bool) {
        if on && !self.offered(switch) || self.is_on(switch) == on {
            return;
        }
        let bits = if on {
            self.on.get() | switch.bit()
        } else {
            self.on.get() & !switch.bit()
        };
        self.on.set(bits);
        tracing::info!(switch = ?switch, on, "debug switch changed");
    }

    /// Every switch off (the mode closed).
    pub fn clear(&self) {
        for switch in Switch::ALL {
            self.set(switch, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_offered_switches_turn_on_and_clear_turns_all_off() {
        let s = Switches::default();
        s.set(Switch::NoScanout, true);
        assert!(!s.is_on(Switch::NoScanout), "not offered");
        s.offer(Switch::NoScanout);
        s.offer(Switch::SlowMotion);
        s.set(Switch::NoScanout, true);
        s.set(Switch::SlowMotion, true);
        assert!(s.is_on(Switch::NoScanout) && s.is_on(Switch::SlowMotion));
        assert!(!s.is_on(Switch::ShowDamage));
        s.clear();
        assert!(Switch::ALL.iter().all(|w| !s.is_on(*w)));
    }
}
