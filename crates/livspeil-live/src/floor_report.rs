// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Floor's report to the Debug mode (A28d). The Floor owns its protocol
//! state on its own thread, so Live asks over the message boundary
//! ([`ToFloor::Inspect`]) and shows the latest answer
//! ([`FromFloor::Inspection`](livspeil_floor::server::FromFloor)). At most
//! one ask is in flight: a Floor that is slow or stopped costs nothing more
//! than an old answer.

use std::cell::RefCell;
use std::rc::Rc;

use livspeil_floor::server::{FloorSender, ToFloor};
use livspeil_inspect::{Inspect, Inspection, Inspector};

/// The Floor's latest answer, and whether an ask is in flight.
#[derive(Debug, Default)]
pub(crate) struct FloorAnswer {
    asked: bool,
    latest: Inspection,
}

impl FloorAnswer {
    /// The Floor answered.
    pub(crate) fn answered(&mut self, answer: Inspection) {
        self.asked = false;
        self.latest = answer;
    }
}

/// The Debug mode's handle on the Floor: asking it asks the Floor (once in
/// flight) and shows its latest answer.
#[derive(Debug, Clone)]
pub struct FloorReport {
    floor: FloorSender,
    answer: Rc<RefCell<FloorAnswer>>,
}

impl FloorReport {
    pub(crate) fn new(floor: FloorSender, answer: Rc<RefCell<FloorAnswer>>) -> Self {
        FloorReport { floor, answer }
    }
}

impl Inspect for FloorReport {
    fn inspect(&self, out: &mut Inspector<'_>) {
        let mut answer = self.answer.borrow_mut();
        if !answer.asked {
            answer.asked = true;
            self.floor.send(ToFloor::Inspect);
        }
        out.include(&answer.latest);
    }
}
