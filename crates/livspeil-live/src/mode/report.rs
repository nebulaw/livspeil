// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A host's report, asked by the Debug mode and answered by the host at its
//! next frame, from the state it owns (A28). Asking sets a flag; the host
//! takes it once per frame ([`HostReport::wanted`]) and answers with a new
//! inspection; the mode shows the latest answer. Closed, the mode never
//! asks, so the host's cost is one flag read per frame.

use std::cell::RefCell;
use std::rc::Rc;

use livspeil_inspect::{Inspect, Inspection, Inspector};

#[derive(Debug, Default)]
struct Slot {
    wanted: bool,
    latest: Inspection,
}

/// One host report: cheap to clone, shared by the host and the mode.
#[derive(Clone, Debug, Default)]
pub struct HostReport(Rc<RefCell<Slot>>);

impl HostReport {
    /// Whether the mode asked since the last answer; taking it clears it.
    #[must_use]
    pub fn wanted(&self) -> bool {
        std::mem::take(&mut self.0.borrow_mut().wanted)
    }

    /// The host's answer, shown until the next.
    pub fn answer(&self, inspection: Inspection) {
        self.0.borrow_mut().latest = inspection;
    }
}

impl Inspect for HostReport {
    fn inspect(&self, out: &mut Inspector<'_>) {
        let mut slot = self.0.borrow_mut();
        slot.wanted = true;
        out.include(&slot.latest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Now(u32);
    impl Inspect for Now {
        fn inspect(&self, out: &mut Inspector<'_>) {
            out.row("frames", self.0);
        }
    }

    #[test]
    fn asked_once_answered_at_the_hosts_frame() {
        let report = HostReport::default();
        assert!(!report.wanted(), "nobody asked");
        assert!(Inspection::of(&report).is_empty(), "no answer yet");
        assert!(report.wanted(), "asking set the flag");
        assert!(!report.wanted(), "taken once");
        report.answer(Inspection::of(&Now(3)));
        assert_eq!(Inspection::of(&report).rows()[0].value, "3");
    }
}
