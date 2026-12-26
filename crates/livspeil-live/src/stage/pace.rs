// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! How far ahead an app is asked for a size (D117).
//!
//! While the desktop takes a window to another size, its app is asked for the
//! sizes on the way, and drawing each takes it a while. A window that grows
//! would be ahead of its picture and show what is behind it, so its app is
//! asked for the size the window will have when the picture after this one is
//! there: until then this one has to cover the window. A picture that is early
//! is cut off at the frame, which nobody sees. So a quick app follows its
//! window closely, and a slow one is asked for nearly the last size at once and
//! its picture comes into view as the window grows.
//!
//! [`Pace`] keeps how long the app took the last times, and counts the longest;
//! [`length`] is what to ask for with that.

use std::collections::VecDeque;
use std::time::Duration;

use livspeil_desk::Size;

/// How far ahead an app is asked before it has ever answered: far enough for
/// a slow one. A quick one is known after a frame.
const FIRST: Duration = Duration::from_millis(100);
/// No answer counts as slower than this. Twice as far ahead a window is all
/// but where it goes.
const SLOWEST: Duration = Duration::from_millis(125);
/// How long a size that was asked for is kept. An app that has drawn for
/// neither it nor a later one by then counts as the slowest.
const KEPT: Duration = Duration::from_millis(250);
/// The sizes kept at most, whatever the screen's rate.
const MOST: usize = 64;
/// The answers that count: one slow picture is forgotten after these.
const TOOK: usize = 4;
/// Lengths less than this apart are the same: nobody sees it, and a length
/// that does not change comes out of a motion that far off.
pub(super) const SAME: f32 = 0.01;

/// How long one app takes from being asked for a size to its picture.
#[derive(Clone, Debug, Default)]
pub(super) struct Pace {
    /// The sizes asked for that no picture has answered, with when.
    asked: VecDeque<(Size, Duration)>,
    took: VecDeque<Duration>,
    /// The size its picture is for.
    drawn: Option<Size>,
}

impl Pace {
    /// How far ahead to ask the app: twice as long as it took at most, of
    /// late. Once for its picture to be there, once more until the next is.
    pub(super) fn lead(&self) -> Duration {
        self.took.iter().max().map_or(FIRST, |took| *took * 2)
    }

    /// The app is asked at `now` for content of `size`. One that has drawn
    /// for that size is not to answer: its picture is there.
    pub(super) fn asked(&mut self, size: Size, now: Duration) {
        let size = whole(size);
        let last = self.asked.back().map(|(last, _)| *last);
        if self.drawn == Some(size) || last == Some(size) {
            return;
        }
        let mut late = false;
        while let Some(&(_, at)) = self.asked.front() {
            let old = now.saturating_sub(at) > KEPT;
            if !old && self.asked.len() < MOST {
                break;
            }
            late |= old;
            self.asked.pop_front();
        }
        if late {
            self.took(SLOWEST);
        }
        self.asked.push_back((size, now));
    }

    /// The picture that is there at `now` was drawn for `size`.
    pub(super) fn drew(&mut self, size: Size, now: Duration) {
        let size = whole(size);
        self.drawn = Some(size);
        let Some(at) = self.asked.iter().position(|(asked, _)| *asked == size) else {
            return;
        };
        self.took(now.saturating_sub(self.asked[at].1));
        self.asked.drain(..=at);
    }

    /// The app took `time` to draw.
    fn took(&mut self, time: Duration) {
        if self.took.len() == TOOK {
            self.took.pop_front();
        }
        self.took.push_back(time.min(SLOWEST));
    }

    /// Nothing moves, and the picture that is there was drawn for `size`.
    /// The clock stands still then: what was asked and is answered later is
    /// not timed.
    pub(super) fn rests(&mut self, size: Size) {
        self.drawn = Some(whole(size));
        self.asked.clear();
    }
}

/// `size` as an app hears it and draws for it: in whole pixels.
fn whole(size: Size) -> Size {
    Size::new(size.width.round(), size.height.round())
}

/// The length to ask an app for, one way: of a window that is `now` long, will
/// be `ahead` long when the app has drawn, and goes to `to`, whose app was
/// asked for `said` last.
///
/// The larger of what the window has and what it will have, so that the
/// picture covers it, in whole pixels as a picture is. While it grows, no less
/// than was asked before: an app that turns out quicker than was thought is
/// asked for nothing until its window has caught up, and is not sent back and
/// forth. The last pixel of the way up is the length it goes to.
pub(super) fn length(now: f32, ahead: f32, to: f32, said: Option<f32>) -> f32 {
    let covering = ahead.max(now);
    let wanted = match said {
        Some(said) if to > now => covering.max(said.min(to)),
        _ => covering,
    };
    if now <= to + SAME && wanted > to - 1.0 {
        to
    } else {
        wanted.ceil()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_millis(16);

    fn size(n: u32) -> Size {
        #[allow(clippy::cast_precision_loss)]
        Size::new(n as f32, 100.0)
    }

    /// A picture comes back for each size asked for, `frames` later.
    fn answers(pace: &mut Pace, from: u32, count: u32, frames: u32) {
        for n in from..from + count {
            pace.asked(size(n), FRAME * n);
            pace.drew(size(n), FRAME * (n + frames));
        }
    }

    #[test]
    fn an_app_is_asked_as_far_ahead_as_it_took_at_most_of_late() {
        let mut pace = Pace::default();
        assert_eq!(pace.lead(), FIRST);
        answers(&mut pace, 0, 1, 1);
        assert_eq!(pace.lead(), FRAME * 2, "from its first answer");
        // One slow picture counts while it is among the last few.
        answers(&mut pace, 10, 1, 5);
        answers(&mut pace, 20, 3, 1);
        assert_eq!(pace.lead(), FRAME * 10);
        answers(&mut pace, 30, 1, 1);
        assert_eq!(pace.lead(), FRAME * 2);
    }

    /// A window that shrinks from rest is asked first for the size it has,
    /// which is the one its picture was drawn for: that is no answer.
    #[test]
    fn a_picture_that_was_there_before_it_was_asked_for_is_no_answer() {
        let mut pace = Pace::default();
        pace.rests(size(7));
        pace.asked(size(7), FRAME);
        pace.drew(size(7), FRAME);
        assert_eq!(pace.lead(), FIRST, "nothing was timed");
        pace.asked(size(6), FRAME * 2);
        pace.drew(size(7), FRAME * 3);
        pace.drew(size(6), FRAME * 5);
        assert_eq!(pace.lead(), FRAME * 6);
        // What an app hears is whole: 640.4 is asked, and 640 is the answer.
        pace.asked(Size::new(640.4, 100.0), FRAME * 10);
        pace.drew(Size::new(640.0, 100.0), FRAME * 11);
        assert_eq!(pace.took.back(), Some(&FRAME));
    }

    /// The clock stands still while nothing moves.
    #[test]
    fn an_answer_that_comes_when_nothing_moves_is_not_timed() {
        let mut pace = Pace::default();
        pace.asked(size(3), FRAME);
        pace.rests(size(1));
        pace.drew(size(3), FRAME);
        assert_eq!(pace.lead(), FIRST);
    }

    /// On a screen that draws often there are many sizes between an app's
    /// pictures.
    #[test]
    fn a_slow_app_is_known_on_a_fast_screen() {
        let often = Duration::from_millis(4);
        let mut pace = Pace::default();
        for n in 0..25 {
            pace.asked(size(n), often * n);
        }
        pace.drew(size(0), often * 25);
        assert_eq!(pace.lead(), often * 50);
    }

    /// An app that draws for none of the sizes it is asked for, in a quarter
    /// of a second, is as slow as any: it is asked for nearly the last size.
    #[test]
    fn an_app_that_does_not_answer_counts_as_the_slowest() {
        let mut pace = Pace::default();
        answers(&mut pace, 0, 4, 1);
        assert_eq!(pace.lead(), FRAME * 2);
        for n in 10..40 {
            pace.asked(size(n), FRAME * n);
        }
        assert_eq!(pace.lead(), SLOWEST * 2);
        // It answers again: one that was skipped is not waited for.
        pace.drew(size(39), FRAME * 40);
        answers(&mut pace, 50, 4, 1);
        assert_eq!(pace.lead(), FRAME * 2);
    }

    #[test]
    fn what_is_kept_is_bounded_whatever_an_app_does() {
        let mut pace = Pace::default();
        for n in 0..1000 {
            pace.asked(size(n), FRAME * n);
            pace.drew(Size::new(-1.0, f32::NAN), FRAME * n);
            assert!(pace.asked.len() <= 1 + 250 / 16);
        }
        // All in one instant, as many as may be.
        for n in 0..1000 {
            pace.asked(size(n), FRAME * 1000);
        }
        assert_eq!(pace.asked.len(), MOST);
        // One that takes for ever is asked no further ahead than the most.
        pace.drew(size(999), Duration::from_secs(600));
        assert_eq!(pace.lead(), SLOWEST * 2);
        answers(&mut pace, 2000, 50, 2);
        assert!(pace.took.len() <= TOOK);
    }

    #[test]
    fn a_window_that_grows_is_never_asked_for_less_than_before() {
        // On its way from 100 to 500, asked far ahead at first.
        assert_eq!(length(100.0, 300.0, 500.0, None), 300.0);
        // The app is quicker than was thought: less far ahead now.
        assert_eq!(length(150.0, 220.0, 500.0, Some(300.0)), 300.0);
        assert_eq!(length(280.0, 340.0, 500.0, Some(300.0)), 340.0);
        // What was asked before is beyond where it goes now: no further.
        assert_eq!(length(280.0, 340.0, 400.0, Some(450.0)), 400.0);
    }

    #[test]
    fn a_length_asked_for_is_whole_and_covers_the_window() {
        // Growing: the next whole pixel, and the last one is where it goes,
        // also where that is no whole number.
        assert_eq!(length(100.0, 300.2, 500.5, None), 301.0);
        assert_eq!(length(480.0, 499.9, 500.5, None), 500.5);
        assert_eq!(length(500.5, 500.5, 500.5, Some(500.5)), 500.5);
        // One that does not change, as a motion of the other gives it.
        assert_eq!(length(400.004, 400.004, 400.0, Some(400.0)), 400.0);
        // Shrinking, it is asked for what it has, whatever was asked, down to
        // the last part of a pixel.
        assert_eq!(length(400.3, 350.0, 200.0, Some(500.0)), 401.0);
        assert_eq!(length(200.4, 200.1, 200.0, Some(201.0)), 201.0);
        // Past where it goes (a spring), it is covered all the same.
        assert_eq!(length(510.2, 505.0, 500.0, Some(500.0)), 511.0);
    }
}
