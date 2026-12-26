// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A window on its way to another size is shown where its app has drawn for
//! (D118): the window and what is in it are one thing, and change together.
//!
//! While the desktop takes a window to another size, its app is asked for the
//! sizes on the way, and drawing each takes it a while. So the window does
//! not go by the clock alone. A [`Trail`] keeps what the app was asked, each
//! step a place and a size; when a picture drawn for one of them is there, the
//! window is shown at that step, and the picture fills it. An app that draws
//! every frame has its window move every frame; one that draws every other
//! frame has it move in steps twice as large.
//!
//! Two things keep the window near the clock. The app is asked for the step
//! the clock will have reached when it has drawn, as long as it took at least
//! of late, so one that keeps its pace is shown on time and none is shown
//! before its time. And no step is waited for
//! longer than [`PATIENCE`]: an app that is slower, or does not answer, has its
//! window go on without its picture, as late as that at most, and the next
//! time its window is not kept waiting at all.

use std::collections::VecDeque;
use std::time::Duration;

use livspeil_desk::{Rect, Size};

/// How long a window waits for its app to draw for a step.
pub(super) const PATIENCE: Duration = Duration::from_millis(100);
/// The steps kept at most, whatever the screen's rate.
const MOST: usize = 64;
/// The answers that count: one slow picture is forgotten after these.
const TOOK: usize = 4;

/// One step of the way: what the app was asked at `at`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Step {
    at: Duration,
    /// Where the window is when its app has drawn for this.
    rect: Rect,
    /// The size of content the app heard, in whole pixels.
    content: Size,
}

/// What one window's app was asked on the way, and what it has drawn.
#[derive(Clone, Debug, Default)]
pub(super) struct Trail {
    /// The steps no picture has answered, oldest first.
    steps: VecDeque<Step>,
    /// Where the window is shown, while that is not where the clock has it.
    shown: Option<Rect>,
    /// How long the app took of late, from a step to its picture.
    took: VecDeque<Duration>,
    /// The size its picture is for.
    drawn: Option<Size>,
    /// When its last picture for a step was there: it hears of the next step
    /// then, not before (the Floor sends a size when the last is answered).
    answered: Duration,
    /// How it is treated on this way, the same from its first step to its
    /// last, so that the steps are even.
    way: Option<Way>,
}

/// How an app is treated on one way of its window.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Way {
    /// How far ahead it is asked.
    lead: Duration,
    /// Whether its window waits for its pictures.
    waits: bool,
}

impl Trail {
    /// How far ahead to ask the app: as long as it took at least, of late,
    /// when it answered in time. So its window is not shown before the clock
    /// has it there; one that has not answered yet, or not in time, is asked
    /// for what the clock has.
    pub(super) fn lead(&self) -> Duration {
        self.way().lead
    }

    /// The way under way, or the one that would begin now.
    fn way(&self) -> Way {
        let in_time = self.took.iter().filter(|took| **took < PATIENCE);
        // As it did the last time it was asked.
        let waits = self.took.back().is_none_or(|took| *took < PATIENCE);
        let lead = in_time.min().copied().filter(|_| waits).unwrap_or_default();
        self.way.unwrap_or(Way { lead, waits })
    }

    /// Where the window is shown, if not where the clock has it.
    pub(super) fn shown(&self) -> Option<Rect> {
        self.shown
    }

    /// The app is asked at `now` for `content`, which is what a window at
    /// `rect` holds. `from` is where the clock has the window now: a way
    /// begins there. A window whose app has shown no picture (its content is
    /// laid out at any size) has nothing to wait for, and goes by the clock.
    pub(super) fn asked(&mut self, from: Rect, rect: Rect, content: Size, now: Duration) {
        if self.drawn.is_none() {
            return;
        }
        let content = whole(content);
        let way = self.way();
        self.way = Some(way);
        self.shown.get_or_insert(from);
        if self.drawn == Some(content) {
            // Its picture is for this already.
            self.steps.clear();
            self.shown = Some(rect);
            return;
        }
        if !way.waits {
            self.shown = Some(rect);
        }
        let step = Step {
            at: now,
            rect,
            content,
        };
        match self.steps.back_mut() {
            // Asked again in the same frame.
            Some(last) if last.at == now => *last = step,
            Some(last) if (last.rect, last.content) == (rect, content) => {}
            _ => {
                if self.steps.len() == MOST {
                    self.give_up();
                }
                // Kept also where the window does not wait: an answer in
                // time says that the app follows again.
                self.steps.push_back(step);
            }
        }
    }

    /// The picture that is there at `now` was drawn for `content`. Returns
    /// whether the window is shown elsewhere for it.
    pub(super) fn drew(&mut self, content: Size, now: Duration) -> bool {
        let content = whole(content);
        self.drawn = Some(content);
        let is_it = |step: &Step| step.content == content;
        let Some(first) = self.steps.iter().position(is_it) else {
            return false;
        };
        // Where the window only moved on, the last of those steps.
        let more = self.steps.iter().skip(first + 1).take_while(|s| is_it(s));
        let last = first + more.count();
        let heard = self.steps[first].at.max(self.answered);
        self.took(now.saturating_sub(heard));
        self.answered = now;
        let waits = self.way().waits;
        if waits {
            self.shown = Some(self.steps[last].rect);
        }
        self.steps.drain(..=last);
        waits
    }

    /// It is `now`: a step the app has had long enough to draw for is taken
    /// without its picture. A step it passed over while it drew another is not
    /// late for that: its time counts from when the app could hear of it.
    /// Returns whether the window is shown elsewhere for it.
    pub(super) fn wait(&mut self, now: Duration) -> bool {
        let mut moved = false;
        let answered = self.answered;
        while self
            .steps
            .front()
            .is_some_and(|step| now.saturating_sub(step.at.max(answered)) >= PATIENCE)
        {
            self.give_up();
            moved = true;
        }
        moved
    }

    /// The clock has the window at rest at `rect`. If it is shown there and
    /// nothing is asked for, it has arrived. Returns whether it has.
    pub(super) fn arrive(&mut self, rect: Rect) -> bool {
        let there = self.steps.is_empty() && self.shown == Some(rect);
        if there {
            self.end();
        }
        there
    }

    /// The window goes by the clock from now on (the pointer has it, or it
    /// leaves): what its app was asked is forgotten.
    pub(super) fn end(&mut self) {
        self.steps.clear();
        (self.shown, self.way) = (None, None);
    }

    /// The oldest step is taken without its picture: its app was too slow.
    fn give_up(&mut self) {
        if let Some(step) = self.steps.pop_front() {
            if self.way().waits {
                self.shown = Some(step.rect);
            }
            self.took(PATIENCE);
        }
    }

    /// The app took `time` to draw.
    fn took(&mut self, time: Duration) {
        if self.took.len() == TOOK {
            self.took.pop_front();
        }
        self.took.push_back(time.min(PATIENCE));
    }
}

/// `size` as an app hears it and draws for it: in whole pixels.
fn whole(size: Size) -> Size {
    Size::new(size.width.round(), size.height.round())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_millis(16);
    const START: Rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
    };

    /// The step of frame `n`: a window that grows by ten pixels a frame.
    fn rect(n: u32) -> Rect {
        #[allow(clippy::cast_precision_loss)]
        Rect::new(0.0, 0.0, 100.0 + 10.0 * n as f32, 100.0)
    }

    fn size(n: u32) -> Size {
        let rect = rect(n);
        Size::new(rect.width, rect.height)
    }

    /// A trail whose app has drawn where it starts, asked for step `n` in
    /// frame `n`.
    fn asked(frames: std::ops::RangeInclusive<u32>) -> Trail {
        let mut trail = Trail::default();
        trail.drew(size(0), Duration::ZERO);
        for n in frames {
            trail.asked(START, rect(n), size(n), FRAME * n);
        }
        trail
    }

    #[test]
    fn a_window_is_shown_where_its_app_has_drawn_for() {
        let mut trail = asked(1..=1);
        assert_eq!(trail.shown(), Some(START), "it waits where it was");
        assert!(trail.drew(size(1), FRAME * 2));
        assert_eq!(trail.shown(), Some(rect(1)));
        // An app that draws every other frame: its window goes in larger steps.
        trail.asked(START, rect(2), size(2), FRAME * 2);
        trail.asked(START, rect(3), size(3), FRAME * 3);
        assert_eq!(trail.shown(), Some(rect(1)));
        assert!(trail.drew(size(3), FRAME * 4));
        assert_eq!(trail.shown(), Some(rect(3)));
        // A picture for a step that was passed over, or for none, moves nothing.
        assert!(!trail.drew(size(2), FRAME * 4));
        assert!(!trail.drew(Size::new(-1.0, f32::NAN), FRAME * 4));
        assert_eq!(trail.shown(), Some(rect(3)));
        // Shown where the clock has it at rest, it has arrived.
        assert!(!trail.arrive(rect(4)));
        assert!(trail.arrive(rect(3)));
        assert_eq!(trail.shown(), None);
    }

    #[test]
    fn a_window_that_only_moves_on_at_one_size_goes_with_the_last_step() {
        let mut trail = asked(1..=1);
        let moved = |x: f32| Rect::new(x, 0.0, 110.0, 100.0);
        trail.asked(START, moved(5.0), size(1), FRAME * 2);
        trail.asked(START, moved(9.0), size(1), FRAME * 3);
        trail.drew(size(1), FRAME * 3);
        assert_eq!(trail.shown(), Some(moved(9.0)));
        // And with a picture that is for it already, at once.
        trail.asked(START, moved(12.0), size(1), FRAME * 4);
        assert_eq!(trail.shown(), Some(moved(12.0)));
    }

    #[test]
    fn a_step_is_not_waited_for_longer_than_patience() {
        let mut trail = asked(1..=3);
        assert!(!trail.wait(FRAME + PATIENCE - Duration::from_millis(1)));
        assert_eq!(trail.shown(), Some(START));
        assert!(trail.wait(FRAME + PATIENCE));
        assert_eq!(trail.shown(), Some(rect(1)), "one step, not all");
        assert!(trail.wait(FRAME * 3 + PATIENCE));
        assert_eq!(trail.shown(), Some(rect(3)));
        // Its picture for a step that was given up comes too late to count.
        assert!(!trail.drew(size(2), Duration::from_secs(1)));
        assert_eq!(trail.shown(), Some(rect(3)));
    }

    /// A slow app passes steps over: the window does not go to one of them
    /// while the app draws for a later one.
    #[test]
    fn a_step_passed_over_is_not_taken_while_the_app_draws_another() {
        let mut trail = asked(1..=4);
        trail.drew(size(1), FRAME * 4);
        // Steps 2 to 4 are older than patience at frame 9, but the app could
        // not hear of them before frame 4.
        trail.asked(START, rect(5), size(5), FRAME * 5);
        assert!(!trail.wait(FRAME * 9));
        assert_eq!(trail.shown(), Some(rect(1)));
        assert!(trail.drew(size(4), FRAME * 9));
        assert_eq!(trail.shown(), Some(rect(4)));
    }

    #[test]
    fn an_app_is_asked_as_far_ahead_as_it_took_and_the_same_all_the_way() {
        let mut trail = asked(1..=1);
        assert_eq!(trail.lead(), Duration::ZERO, "not known yet");
        trail.drew(size(1), FRAME * 4);
        trail.asked(START, rect(2), size(2), FRAME * 4);
        assert_eq!(trail.lead(), Duration::ZERO, "on this way as it began");
        trail.drew(size(2), FRAME * 5);
        assert!(trail.arrive(rect(2)));
        // On the next as it took at least: its window is never ahead.
        assert_eq!(trail.lead(), FRAME);
    }

    #[test]
    fn a_window_whose_app_has_shown_no_picture_goes_by_the_clock() {
        let mut trail = Trail::default();
        trail.asked(START, rect(1), size(1), FRAME);
        assert_eq!(trail.shown(), None);
        assert!(!trail.wait(FRAME + PATIENCE));
    }

    /// An app that did not answer in time has its window go by the clock the
    /// next time, and is asked for what the clock has. When it answers in
    /// time again, its window waits for it again.
    #[test]
    fn a_window_does_not_wait_for_an_app_that_did_not_answer() {
        let mut trail = asked(1..=20);
        trail.wait(FRAME * 21);
        assert_eq!(trail.shown(), Some(rect(14)), "this time it waited");
        trail.end();
        assert_eq!(trail.lead(), Duration::ZERO);
        let later = FRAME * 100;
        trail.asked(START, rect(1), size(1), later);
        assert_eq!(trail.shown(), Some(rect(1)), "by the clock");
        trail.asked(START, rect(2), size(2), later + FRAME);
        // A picture for a step it passed does not take the window back.
        assert!(!trail.drew(size(1), later + FRAME * 2));
        assert_eq!(trail.shown(), Some(rect(2)));
        // It answers the last step in time too: the next time its window
        // waits, and it is asked as far ahead as it took now, not as long as
        // it was waited for before.
        assert!(!trail.drew(size(2), later + FRAME * 3));
        assert!(trail.arrive(rect(2)));
        assert!(trail.took.contains(&PATIENCE));
        trail.asked(rect(2), rect(3), size(3), later + FRAME * 40);
        assert_eq!(trail.shown(), Some(rect(2)));
        assert_eq!(trail.lead(), FRAME);
    }

    /// An app that is busy hears of the next step when it has drawn the last:
    /// the time it takes counts from then.
    #[test]
    fn the_time_an_app_takes_counts_from_when_it_could_hear() {
        let mut trail = asked(1..=1);
        trail.drew(size(1), FRAME * 3);
        trail.asked(START, rect(2), size(2), FRAME * 2);
        trail.asked(START, rect(3), size(3), FRAME * 3);
        // Asked in frame 2, heard in frame 3, drawn in frame 5.
        trail.drew(size(2), FRAME * 5);
        assert_eq!(trail.took.back(), Some(&(FRAME * 2)));
    }

    #[test]
    fn what_is_kept_is_bounded_whatever_an_app_does() {
        let mut trail = Trail::default();
        for n in 0..1000 {
            // All in one instant but the last: as many as may be.
            let now = Duration::from_nanos(u64::from(n));
            trail.asked(START, rect(n), size(n), now);
            trail.drew(Size::new(f32::INFINITY, -3.0), now);
        }
        assert_eq!(trail.steps.len(), MOST);
        assert!(trail.took.len() <= TOOK);
        // The oldest were taken as they made room.
        assert_eq!(trail.shown(), Some(rect(999 - 64)));
    }

    #[test]
    fn a_window_the_pointer_takes_goes_by_the_clock() {
        let mut trail = asked(1..=3);
        trail.end();
        assert_eq!(trail.shown(), None);
        assert!(!trail.drew(size(2), FRAME * 4), "nothing is waited for");
    }
}
