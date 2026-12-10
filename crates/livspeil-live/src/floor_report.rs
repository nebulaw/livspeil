// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Floor's report to the Debug mode (A28d). The Floor owns its protocol
//! state on its own thread, so Live asks over the message boundary
//! ([`ToFloor::Inspect`]) and shows the latest answer
//! ([`FromFloor::Inspection`](livspeil_floor::server::FromFloor)). At most
//! one ask is in flight: a Floor that is slow or stopped costs nothing more
//! than an old answer, marked as such after [`NO_ANSWER`].

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use livspeil_floor::server::{FloorSender, ToFloor};
use livspeil_inspect::{Inspect, Inspection, Inspector};

/// How long an ask goes unanswered before the report says so.
pub const NO_ANSWER: Duration = Duration::from_secs(1);

/// The Floor's latest answer, and when the ask in flight was sent.
#[derive(Debug, Default)]
pub(crate) struct FloorAnswer {
    asked: Option<Instant>,
    latest: Inspection,
}

impl FloorAnswer {
    /// The Floor answered.
    pub(crate) fn answered(&mut self, answer: Inspection) {
        self.asked = None;
        self.latest = answer;
    }

    /// Whether to ask now (nothing in flight); marks the ask sent.
    fn ask(&mut self, now: Instant) -> bool {
        if self.asked.is_some() {
            return false;
        }
        self.asked = Some(now);
        true
    }

    /// The latest answer, after a "no answer" row when the ask in flight
    /// is older than [`NO_ANSWER`].
    fn write(&self, now: Instant, out: &mut Inspector<'_>) {
        if let Some(waited) = self.asked.map(|at| now.saturating_duration_since(at))
            && waited >= NO_ANSWER
        {
            out.row(
                "no answer",
                format!(
                    "asked {:.1} s ago; the rows below are older",
                    waited.as_secs_f32()
                ),
            );
        }
        out.include(&self.latest);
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
        let now = Instant::now();
        let mut answer = self.answer.borrow_mut();
        if answer.ask(now) {
            self.floor.send(ToFloor::Inspect);
        }
        answer.write(now, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Shown<'a>(&'a FloorAnswer, Instant);
    impl Inspect for Shown<'_> {
        fn inspect(&self, out: &mut Inspector<'_>) {
            self.0.write(self.1, out);
        }
    }

    fn labels(answer: &FloorAnswer, now: Instant) -> Vec<String> {
        Inspection::of(&Shown(answer, now))
            .rows()
            .iter()
            .map(|r| r.label.clone())
            .collect()
    }

    #[test]
    fn one_ask_in_flight_and_a_silent_floor_is_marked() {
        struct Old;
        impl Inspect for Old {
            fn inspect(&self, out: &mut Inspector<'_>) {
                out.row("output", "old");
            }
        }
        let t0 = Instant::now();
        let mut answer = FloorAnswer::default();
        assert!(answer.ask(t0));
        assert!(!answer.ask(t0 + NO_ANSWER), "one ask in flight");
        answer.answered(Inspection::of(&Old));
        assert_eq!(labels(&answer, t0 + NO_ANSWER), ["output"]);
        assert!(answer.ask(t0 + NO_ANSWER));
        assert_eq!(labels(&answer, t0 + NO_ANSWER), ["output"], "not yet late");
        assert_eq!(
            labels(&answer, t0 + NO_ANSWER * 2),
            ["no answer", "output"],
            "a silent Floor is marked over the old rows"
        );
    }
}
