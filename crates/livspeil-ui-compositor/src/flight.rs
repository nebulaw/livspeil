// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! The frames an output has and has not answered about.
//!
//! A frame put on an output is one [`Flight`] in [`Flights`] until the output
//! says what became of it: shown, refused or let go. That is the only record of
//! it. Whether a frame is awaited, and which content is still on its way, are
//! read from it; an ending removes the flight, so a frame ends once.
//!
//! Nothing here can fail. A frame's content is put in order when it is made
//! ([`Draft`]), an answer that matches no flight is counted, and a list that is
//! full gives up its oldest flight: bookkeeping never ends a session (D97).
//!
//! At most one flight is awaited. One whose answer does not come in time, or
//! that another frame overtook, is overdue: it holds nothing up any more, but
//! still ends by its own late answer, which says nothing about newer ones.

use std::sync::Arc;
use std::time::Duration;

use super::{ContentId, NodeId};

/// The most frames without an answer that are kept.
pub const MAX_FLIGHTS: usize = 64;
/// The most content identities one frame carries.
pub const MAX_CONTENT_PER_FRAME: usize = 4096;

/// What of an output carries a frame. Composed and direct frames cannot be
/// taken for each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OutputTarget {
    /// A compositor-owned output buffer.
    Buffer(u64),
    /// A client-owned buffer shown directly.
    Client(ContentId),
}

/// One surface's contribution to a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PresentedContent {
    /// Scene surface identity.
    pub surface: NodeId,
    /// Content generation captured at the client commit boundary.
    pub generation: u64,
    /// Whether this contribution reached the output without composition.
    pub zero_copy: bool,
}

impl PresentedContent {
    /// Whether it is the same content, however it was shown.
    fn is(&self, other: &Self) -> bool {
        (self.surface, self.generation) == (other.surface, other.generation)
    }
}

/// What a frame about to be put on an output shows. It becomes a flight
/// ([`Flights::submit`]) or is abandoned ([`Flights::abandon`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[must_use = "a frame is submitted or abandoned"]
pub struct Draft(Arc<[PresentedContent]>);

impl Draft {
    /// A frame showing `content`, in any order: kept by surface, each surface
    /// once (its first), and no more than [`MAX_CONTENT_PER_FRAME`]. What
    /// identifies no content (the scene's root, the generation 0) is left out.
    pub fn new(content: impl IntoIterator<Item = PresentedContent>) -> Self {
        let mut content: Vec<_> = content
            .into_iter()
            .filter(|content| content.surface != super::ROOT && content.generation != 0)
            .take(MAX_CONTENT_PER_FRAME)
            .collect();
        content.sort_by_key(|content| content.surface);
        content.dedup_by_key(|content| content.surface);
        Self(content.into())
    }

    /// What it shows, by surface.
    #[must_use]
    pub fn content(&self) -> &[PresentedContent] {
        &self.0
    }
}

/// A frame the output has not answered about.
#[derive(Clone, Debug)]
struct Flight {
    target: OutputTarget,
    content: Arc<[PresentedContent]>,
    deadline: Duration,
    overdue: bool,
}

/// How the output ended the flight of a frame it had accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Terminal {
    /// The output showed the frame.
    Shown,
    /// The output refused the frame (a direct-scanout candidate it could not use).
    Refused,
    /// The output let go of the frame's target without showing it.
    Released,
}

/// What an answer of the output ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answered {
    /// Whether it was the frame awaited, and not an overdue one.
    pub awaited: bool,
    /// Shown: everything the frame showed. Otherwise the content that no other
    /// flight carries: it will not be shown by a frame already on its way.
    pub content: Vec<PresentedContent>,
}

/// Counters of the flights, for logs and the Debug mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FlightStats {
    /// Frames put on the output.
    pub submitted: u64,
    /// Frames it showed.
    pub shown: u64,
    /// Frames it refused.
    pub refused: u64,
    /// Frames it let go of without showing.
    pub released: u64,
    /// Frames replaced on their target before an answer.
    pub replaced: u64,
    /// Frames no longer asked about: a pause, a new screen, or the end.
    pub reset: u64,
    /// Frames given up because too many had no answer.
    pub lost: u64,
    /// Frames that never reached the output.
    pub abandoned: u64,
    /// Frames whose answer did not come in time.
    pub overdue: u64,
    /// Frames put on the output while another was awaited.
    pub overlapped: u64,
    /// Shown or refused answers that matched no flight (duplicates, or from
    /// before a reset).
    pub unmatched: u64,
}

/// The frames an output has not answered about, oldest first.
#[derive(Clone, Debug)]
pub struct Flights {
    flights: Vec<Flight>,
    /// How long a frame may wait for its answer before nothing waits for it.
    timeout: Duration,
    stats: FlightStats,
}

fn count(counter: &mut u64) {
    *counter = counter.saturating_add(1);
}

impl Flights {
    /// No frame yet; one is awaited for `timeout`.
    #[must_use]
    pub fn new(timeout: Duration) -> Self {
        Self {
            flights: Vec::new(),
            timeout,
            stats: FlightStats::default(),
        }
    }

    /// The counters.
    #[must_use]
    pub const fn stats(&self) -> FlightStats {
        self.stats
    }

    /// How many frames have no answer, the overdue ones included.
    #[must_use]
    pub fn len(&self) -> usize {
        self.flights.len()
    }

    /// Whether every frame was answered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.flights.is_empty()
    }

    /// Until when a frame is awaited, if one is.
    #[must_use]
    pub fn awaited_until(&self) -> Option<Duration> {
        let mut flights = self.flights.iter().rev();
        flights.find(|f| !f.overdue).map(|f| f.deadline)
    }

    /// `draft` was put on `target` at `now` and is awaited. Returns the content
    /// of a frame it replaced there (or that was given up to make room) that no
    /// flight carries any more.
    pub fn submit(
        &mut self,
        draft: Draft,
        target: OutputTarget,
        now: Duration,
    ) -> Vec<PresentedContent> {
        let mut ended = Vec::new();
        if let Some(at) = self.flights.iter().position(|f| f.target == target) {
            ended.extend(self.flights.remove(at).content.iter().copied());
            count(&mut self.stats.replaced);
        }
        if self.flights.len() >= MAX_FLIGHTS {
            ended.extend(self.flights.remove(0).content.iter().copied());
            count(&mut self.stats.lost);
        }
        for overtaken in self.flights.iter_mut().filter(|f| !f.overdue) {
            overtaken.overdue = true;
            count(&mut self.stats.overlapped);
        }
        self.flights.push(Flight {
            target,
            content: draft.0,
            deadline: now.saturating_add(self.timeout),
            overdue: false,
        });
        count(&mut self.stats.submitted);
        self.not_carried(ended)
    }

    /// `draft` never reached the output: its content that no flight carries.
    pub fn abandon(&mut self, draft: &Draft) -> Vec<PresentedContent> {
        count(&mut self.stats.abandoned);
        self.not_carried(draft.0.iter().copied())
    }

    /// Stop waiting for a frame whose answer has not come by `now`: the output
    /// may have lost it, and nothing else would end the wait.
    pub fn expire(&mut self, now: Duration) {
        for late in self.flights.iter_mut() {
            if !late.overdue && late.deadline <= now {
                late.overdue = true;
                count(&mut self.stats.overdue);
            }
        }
    }

    /// The output says what became of the frame on `target`. `None` for no
    /// flight there: a duplicate, or from before a reset.
    pub fn answer(&mut self, target: OutputTarget, how: Terminal) -> Option<Answered> {
        let Some(at) = self.flights.iter().position(|f| f.target == target) else {
            // A buffer is let go of after it was shown, too: only the other
            // answers are worth counting.
            if how != Terminal::Released {
                count(&mut self.stats.unmatched);
            }
            return None;
        };
        let flight = self.flights.remove(at);
        let content = flight.content.iter().copied();
        let content = match how {
            Terminal::Shown => {
                count(&mut self.stats.shown);
                content.collect()
            }
            Terminal::Refused => {
                count(&mut self.stats.refused);
                self.not_carried(content)
            }
            Terminal::Released => {
                count(&mut self.stats.released);
                self.not_carried(content)
            }
        };
        Some(Answered {
            awaited: !flight.overdue,
            content,
        })
    }

    /// Nothing is asked about any more. Returns the content of every flight,
    /// each once.
    pub fn reset(&mut self) -> Vec<PresentedContent> {
        let flights = std::mem::take(&mut self.flights);
        let ended = u64::try_from(flights.len()).unwrap_or(u64::MAX);
        self.stats.reset = self.stats.reset.saturating_add(ended);
        self.not_carried(flights.iter().flat_map(|f| f.content.iter().copied()))
    }

    /// `content` that no flight carries, each once. A generation may be in
    /// several frames (a window that did not change), and has ended only with
    /// the last of them.
    fn not_carried(
        &self,
        content: impl IntoIterator<Item = PresentedContent>,
    ) -> Vec<PresentedContent> {
        let mut ended: Vec<_> = content.into_iter().collect();
        ended.sort_unstable();
        ended.dedup_by(|a, b| a.is(b));
        // Each flight's content is ordered by surface.
        ended.retain(|content| {
            !self.flights.iter().any(|flight| {
                let at = flight
                    .content
                    .binary_search_by_key(&content.surface, |carried| carried.surface);
                at.is_ok_and(|at| flight.content[at].is(content))
            })
        });
        ended
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(1);
    const A: OutputTarget = OutputTarget::Buffer(0);
    const B: OutputTarget = OutputTarget::Buffer(1);
    const APP: OutputTarget = OutputTarget::Client(ContentId(0));

    fn ms(at: u64) -> Duration {
        Duration::from_millis(at)
    }

    fn shows(surface: u64, generation: u64) -> PresentedContent {
        PresentedContent {
            surface: NodeId(surface),
            generation,
            zero_copy: false,
        }
    }

    fn draft(content: &[(u64, u64)]) -> Draft {
        Draft::new(content.iter().map(|&(s, g)| shows(s, g)))
    }

    fn flights() -> Flights {
        Flights::new(TIMEOUT)
    }

    #[test]
    fn a_draft_is_put_in_order_and_what_names_no_content_is_left_out() {
        let content = [(9, 1), (2, 5), (0, 3), (4, 0), (2, 6)];
        assert_eq!(draft(&content).content(), [shows(2, 5), shows(9, 1)]);
        let many = (1..=MAX_CONTENT_PER_FRAME as u64 + 10).map(|s| shows(s, 1));
        assert_eq!(Draft::new(many).content().len(), MAX_CONTENT_PER_FRAME);
    }

    #[test]
    fn a_frame_is_awaited_until_its_answer_and_ends_once() {
        for how in [Terminal::Shown, Terminal::Refused, Terminal::Released] {
            let mut flights = flights();
            assert_eq!(flights.submit(draft(&[(1, 4)]), A, ms(5)), []);
            assert_eq!(flights.awaited_until(), Some(ms(5) + TIMEOUT));
            let ended = Answered {
                awaited: true,
                content: vec![shows(1, 4)],
            };
            assert_eq!(flights.answer(A, how), Some(ended), "{how:?}");
            assert!(flights.is_empty() && flights.awaited_until().is_none());
            assert_eq!(flights.answer(A, how), None, "a duplicate");
            let counted = u64::from(how != Terminal::Released);
            assert_eq!(flights.stats().unmatched, counted, "{how:?}");
        }
    }

    #[test]
    fn an_answer_for_another_target_changes_nothing() {
        let mut flights = flights();
        let _ = flights.submit(draft(&[(1, 4)]), APP, ms(1));
        // The same number, another kind of target.
        assert_eq!(flights.answer(A, Terminal::Shown), None);
        assert!(flights.awaited_until().is_some());
        assert!(flights.answer(APP, Terminal::Shown).is_some());
    }

    #[test]
    fn an_overdue_frame_holds_nothing_up_and_still_ends_by_its_own_answer() {
        let mut flights = flights();
        let _ = flights.submit(draft(&[(1, 4)]), A, ms(0));
        flights.expire(TIMEOUT - ms(1));
        assert!(flights.awaited_until().is_some());
        flights.expire(TIMEOUT);
        flights.expire(TIMEOUT * 2);
        assert_eq!(flights.awaited_until(), None);
        assert_eq!(flights.stats().overdue, 1, "counted once");
        let _ = flights.submit(draft(&[(1, 5)]), B, TIMEOUT * 2);
        assert_eq!(flights.stats().overlapped, 0, "it was not awaited");

        let late = flights.answer(A, Terminal::Shown).expect("its flight");
        assert_eq!(late.content, [shows(1, 4)]);
        assert!(!late.awaited);
        assert!(flights.awaited_until().is_some(), "the newer is untouched");
    }

    #[test]
    fn a_frame_put_over_an_awaited_one_is_the_one_awaited() {
        let mut flights = flights();
        let _ = flights.submit(draft(&[(1, 4)]), A, ms(0));
        let _ = flights.submit(draft(&[(1, 5)]), B, ms(7));
        assert_eq!(flights.stats().overlapped, 1);
        assert_eq!(flights.awaited_until(), Some(ms(7) + TIMEOUT));
        assert!(!flights.answer(A, Terminal::Shown).expect("late").awaited);
        assert!(flights.answer(B, Terminal::Shown).expect("newest").awaited);
    }

    #[test]
    fn content_ends_with_the_last_flight_that_carries_it() {
        let mut flights = flights();
        let _ = flights.submit(draft(&[(1, 4), (2, 7)]), A, ms(0));
        let _ = flights.submit(draft(&[(1, 5), (2, 7)]), B, ms(1));
        let released = flights.answer(A, Terminal::Released).expect("its flight");
        assert_eq!(released.content, [shows(1, 4)], "2 is still on its way");
        assert_eq!(flights.abandon(&draft(&[(2, 7), (3, 1)])), [shows(3, 1)]);
        // On the way it may go directly: the same content.
        let direct = PresentedContent {
            zero_copy: true,
            ..shows(1, 5)
        };
        assert_eq!(flights.abandon(&Draft::new([direct])), []);
        assert_eq!(flights.reset(), [shows(1, 5), shows(2, 7)]);
    }

    #[test]
    fn a_replaced_frame_ends_with_what_the_new_one_does_not_carry() {
        let mut flights = flights();
        let _ = flights.submit(draft(&[(1, 4), (2, 7)]), A, ms(0));
        let ended = flights.submit(draft(&[(1, 5), (2, 7)]), A, ms(1));
        assert_eq!(ended, [shows(1, 4)]);
        assert_eq!((flights.len(), flights.stats().replaced), (1, 1));
        assert_eq!(flights.stats().overlapped, 0, "it is gone, not overtaken");
    }

    #[test]
    fn a_reset_ends_every_flight_once_and_late_answers_find_none() {
        let mut flights = flights();
        let _ = flights.submit(draft(&[(1, 4)]), A, ms(0));
        let _ = flights.submit(draft(&[(1, 4), (3, 2)]), B, ms(1));
        assert_eq!(flights.reset(), [shows(1, 4), shows(3, 2)]);
        assert_eq!(flights.reset(), []);
        assert_eq!(flights.answer(A, Terminal::Shown), None);
        let _ = flights.submit(draft(&[(1, 5)]), APP, ms(2));
        assert_eq!(flights.answer(B, Terminal::Refused), None);
        assert!(flights.awaited_until().is_some());
        assert_eq!((flights.stats().reset, flights.stats().unmatched), (2, 2));
    }

    #[test]
    fn an_output_that_never_answers_keeps_a_bounded_number_of_frames() {
        let mut flights = flights();
        let mut ended = Vec::new();
        for n in 1..=MAX_FLIGHTS as u64 + 3 {
            ended.extend(flights.submit(draft(&[(1, n)]), OutputTarget::Buffer(n), ms(n)));
        }
        assert_eq!(ended, [shows(1, 1), shows(1, 2), shows(1, 3)]);
        assert_eq!((flights.len(), flights.stats().lost), (MAX_FLIGHTS, 3));
        assert!(flights.awaited_until().is_some());
    }

    /// Whatever order a seeded, hostile output and host act in: at most one
    /// frame is awaited, every submitted frame ends once, and no content is
    /// said to have ended while a flight carries it.
    #[test]
    fn hostile_orders_end_every_frame_once() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = |below: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % below
        };
        let mut flights = flights();
        let mut now = Duration::ZERO;
        for _ in 0..20_000 {
            now += ms(next(900));
            let target = match next(5) {
                0 => APP,
                n => OutputTarget::Buffer(n),
            };
            let frame = draft(&[(1, next(6)), (2, next(6)), (next(4), 1)]);
            let ended = match next(8) {
                0..=2 => flights.submit(frame, target, now),
                3 => flights
                    .answer(target, Terminal::Shown)
                    .map_or(vec![], |_| vec![]),
                4 => flights
                    .answer(target, Terminal::Refused)
                    .map_or(vec![], |a| a.content),
                5 => flights
                    .answer(target, Terminal::Released)
                    .map_or(vec![], |a| a.content),
                6 => flights.abandon(&frame),
                _ if next(20) == 0 => flights.reset(),
                _ => {
                    flights.expire(now);
                    vec![]
                }
            };
            let awaited = flights.flights.iter().filter(|f| !f.overdue).count();
            assert!(awaited <= 1);
            for content in ended {
                let carried = flights.flights.iter().flat_map(|f| f.content.iter());
                assert!(!carried.clone().any(|c| c.is(&content)));
            }
            let s = flights.stats();
            let over = s.shown + s.refused + s.released + s.replaced + s.reset + s.lost;
            assert_eq!(s.submitted, over + flights.len() as u64);
        }
        assert!(flights.stats().shown > 100 && flights.stats().overdue > 100);
    }
}
