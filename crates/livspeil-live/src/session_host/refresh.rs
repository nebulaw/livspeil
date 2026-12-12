// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Variable refresh: when the screen's refresh follows an app's frames
//! (D94, amended December 12 by A38).
//!
//! It helps an app that draws at its own steady rate, a game or a video:
//! each frame is shown when it is ready, with no tearing and no judder from
//! waiting for a fixed refresh. It hurts everything else. A still picture
//! lets the panel idle at its lowest rate, and the next picture is then a
//! jump in rate, which many panels show as a flicker in brightness (feh
//! switching images in fullscreen, A38).
//!
//! So with `vrr = "auto"` it is on only while the window that covers the
//! screen sends frames steadily: none more than [`MAX_GAP`] apart for
//! [`STEADY_FOR`]. Once on it stays on through a hitch, and goes off after
//! [`IDLE_AFTER`] without a frame, or as soon as no window covers the
//! screen. A slideshow, an idle browser or a short scroll never turn it
//! on. A window that says what it shows (`wp_content_type_v1`) is taken
//! at its word: a game or a video turns it on with its first frame (it
//! still goes off when idle), a photo never does. `"fullscreen"` keeps the first rule (on while any app covers the
//! screen); `"off"` never asks for it.

use std::time::{Duration, Instant};

use livspeil_floor::server::ContentKind;
use livspeil_ui_core::SurfaceId;

use crate::seat::Vrr;

/// The longest gap between two frames of a steady run: about 15 frames a
/// second, so a 24 fps video counts and a slideshow does not.
pub(super) const MAX_GAP: Duration = Duration::from_millis(70);
/// How long frames must come steadily before variable refresh goes on:
/// long enough that scrolling a page or a short animation does not.
pub(super) const STEADY_FOR: Duration = Duration::from_secs(1);
/// How long without a frame before it goes off again: longer than a game's
/// hitch, short enough that a paused video soon has a fixed refresh.
pub(super) const IDLE_AFTER: Duration = Duration::from_millis(500);

/// The variable refresh decision for one screen, fed by the frames drawn.
#[derive(Debug)]
pub(super) struct Refresh {
    mode: Vrr,
    /// The window that covers the screen, as of the last frame.
    covering: Option<SurfaceId>,
    /// When its current run of steady frames began.
    run_since: Option<Instant>,
    /// When it last brought a new frame.
    last: Option<Instant>,
    /// What it says it shows, as of the last frame.
    kind: ContentKind,
    on: bool,
}

impl Refresh {
    pub(super) fn new(mode: Vrr) -> Self {
        Refresh {
            mode,
            covering: None,
            run_since: None,
            last: None,
            kind: ContentKind::None,
            on: false,
        }
    }

    /// `seat.toml`'s mode changed (D100): the next decision follows it.
    pub(super) fn set_mode(&mut self, mode: Vrr) {
        self.mode = mode;
    }

    /// A frame drawn at `now`: `covering` is the window that is the whole
    /// screen, if one is, with what it says it shows, and `new_frame`
    /// whether it brought a new frame (not a redraw of something else).
    /// Returns whether variable refresh should be on.
    pub(super) fn frame(
        &mut self,
        now: Instant,
        covering: Option<(SurfaceId, ContentKind)>,
        new_frame: bool,
    ) -> bool {
        let (covering, kind) = covering.map_or((None, ContentKind::None), |(s, k)| (Some(s), k));
        self.kind = kind;
        if covering != self.covering {
            // Another window, or none: what the last one did says nothing.
            self.covering = covering;
            self.run_since = None;
            self.last = None;
            self.on = false;
        }
        if covering.is_some() && new_frame {
            let continues = self
                .last
                .is_some_and(|last| now.saturating_duration_since(last) <= MAX_GAP);
            if !continues {
                self.run_since = Some(now);
            }
            self.last = Some(now);
        }
        self.settle(now)
    }

    /// The decision at `now` with no frame drawn (the idle check, at
    /// [`Refresh::deadline`]). Returns whether it should be on.
    pub(super) fn settle(&mut self, now: Instant) -> bool {
        let covered = self.covering.is_some();
        self.on = match self.mode {
            Vrr::Off => false,
            Vrr::Fullscreen => covered,
            Vrr::Auto => {
                let wanted = match self.kind {
                    ContentKind::Game | ContentKind::Video => true,
                    ContentKind::Photo => false,
                    ContentKind::None => self.on || self.steady(),
                };
                covered && self.flowing(now) && wanted
            }
        };
        self.on
    }

    /// When the decision changes with no frame drawn: the idle deadline,
    /// while it is on in `auto`.
    pub(super) fn deadline(&self) -> Option<Instant> {
        if !self.on || self.mode != Vrr::Auto {
            return None;
        }
        self.last.map(|last| last + IDLE_AFTER)
    }

    /// The covering window brought a frame less than [`IDLE_AFTER`] ago.
    fn flowing(&self, now: Instant) -> bool {
        self.last
            .is_some_and(|last| now.saturating_duration_since(last) < IDLE_AFTER)
    }

    /// Its current run of frames has lasted [`STEADY_FOR`].
    fn steady(&self) -> bool {
        match (self.run_since, self.last) {
            (Some(since), Some(last)) => last.saturating_duration_since(since) >= STEADY_FOR,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: Option<(SurfaceId, ContentKind)> = Some((SurfaceId(7), ContentKind::None));

    /// Frames of the covering app every `every` for `for_`, from `start`;
    /// the decision after each, and the time of the last.
    fn frames(
        r: &mut Refresh,
        start: Instant,
        every: Duration,
        for_: Duration,
    ) -> (Vec<bool>, Instant) {
        let mut at = start;
        let mut out = Vec::new();
        while at <= start + for_ {
            out.push(r.frame(at, APP, true));
            at += every;
        }
        (out, at - every)
    }

    #[test]
    fn a_game_turns_it_on_after_a_second_of_steady_frames() {
        let mut r = Refresh::new(Vrr::Auto);
        let t = Instant::now();
        let (on, _) = frames(
            &mut r,
            t,
            Duration::from_millis(16),
            Duration::from_millis(1500),
        );
        let first = on.iter().position(|&o| o).expect("turned on");
        // Not before a second of frames, and on from then.
        assert!(Duration::from_millis(16) * u32::try_from(first).unwrap() >= STEADY_FOR);
        assert!(on[first..].iter().all(|&o| o));
    }

    #[test]
    fn a_video_at_24_frames_a_second_counts() {
        let mut r = Refresh::new(Vrr::Auto);
        let (on, _) = frames(
            &mut r,
            Instant::now(),
            Duration::from_millis(42),
            Duration::from_secs(2),
        );
        assert_eq!(on.last(), Some(&true));
    }

    #[test]
    fn a_slideshow_never_turns_it_on() {
        let mut r = Refresh::new(Vrr::Auto);
        let (on, _) = frames(
            &mut r,
            Instant::now(),
            Duration::from_millis(600),
            Duration::from_secs(10),
        );
        assert!(on.iter().all(|&o| !o));
        assert_eq!(r.deadline(), None, "nothing to wake for");
    }

    #[test]
    fn a_short_scroll_does_not_turn_it_on() {
        let mut r = Refresh::new(Vrr::Auto);
        let t = Instant::now();
        let (on, last) = frames(
            &mut r,
            t,
            Duration::from_millis(16),
            Duration::from_millis(600),
        );
        assert!(on.iter().all(|&o| !o));
        // A pause, then another short burst: the run starts again.
        let (on, _) = frames(
            &mut r,
            last + Duration::from_millis(300),
            Duration::from_millis(16),
            Duration::from_millis(600),
        );
        assert!(on.iter().all(|&o| !o));
    }

    #[test]
    fn a_hitch_keeps_it_on_and_idling_turns_it_off_at_the_deadline() {
        let mut r = Refresh::new(Vrr::Auto);
        let t = Instant::now();
        let (_, last) = frames(
            &mut r,
            t,
            Duration::from_millis(16),
            Duration::from_millis(1200),
        );
        assert!(r.settle(last));
        // A 200 ms hitch (loading): still on.
        assert!(r.frame(last + Duration::from_millis(200), APP, true));
        let last = last + Duration::from_millis(200);
        // Nothing more: on until the deadline, off at it.
        let deadline = r.deadline().expect("a deadline while on");
        assert_eq!(deadline, last + IDLE_AFTER);
        assert!(r.settle(deadline - Duration::from_millis(1)));
        assert!(!r.settle(deadline));
        assert_eq!(r.deadline(), None);
    }

    #[test]
    fn redraws_of_something_else_are_not_frames_of_the_app() {
        let mut r = Refresh::new(Vrr::Auto);
        let t = Instant::now();
        let mut at = t;
        while at < t + Duration::from_secs(2) {
            assert!(!r.frame(at, APP, false), "a clock under the app, a title");
            at += Duration::from_millis(16);
        }
    }

    #[test]
    fn another_window_or_none_starts_over() {
        let mut r = Refresh::new(Vrr::Auto);
        let t = Instant::now();
        let (_, last) = frames(
            &mut r,
            t,
            Duration::from_millis(16),
            Duration::from_millis(1200),
        );
        assert!(r.settle(last));
        let next = last + Duration::from_millis(16);
        assert!(
            !r.frame(next, Some((SurfaceId(8), ContentKind::None)), true),
            "another app"
        );
        assert!(!r.frame(next, None, false), "the desktop");
    }

    #[test]
    fn a_game_or_a_video_that_says_so_turns_it_on_with_its_first_frame() {
        for kind in [ContentKind::Game, ContentKind::Video] {
            let mut r = Refresh::new(Vrr::Auto);
            let t = Instant::now();
            let app = Some((SurfaceId(7), kind));
            assert!(r.frame(t, app, true), "{kind:?}: at once");
            // Paused: off after the idle time, as any app.
            let deadline = r.deadline().expect("a deadline while on");
            assert!(!r.settle(deadline), "{kind:?}: off when idle");
            // And on again with its next frame.
            assert!(r.frame(deadline + Duration::from_secs(1), app, true));
        }
    }

    #[test]
    fn a_window_that_says_photo_never_turns_it_on() {
        let mut r = Refresh::new(Vrr::Auto);
        let photo = Some((SurfaceId(7), ContentKind::Photo));
        let t = Instant::now();
        let mut at = t;
        while at < t + Duration::from_secs(3) {
            assert!(!r.frame(at, photo, true), "even drawing steadily");
            at += Duration::from_millis(16);
        }
    }

    #[test]
    fn a_window_that_starts_saying_game_turns_it_on_at_its_next_frame() {
        let mut r = Refresh::new(Vrr::Auto);
        let t = Instant::now();
        assert!(!r.frame(t, APP, true));
        let game = Some((SurfaceId(7), ContentKind::Game));
        assert!(r.frame(t + Duration::from_millis(16), game, true));
        // Saying nothing again: judged by its frames, it has not run a
        // second yet, but it was on and still draws, so it stays on.
        assert!(r.frame(t + Duration::from_millis(32), APP, true));
    }

    #[test]
    fn fullscreen_and_off_keep_their_rules() {
        let t = Instant::now();
        let mut full = Refresh::new(Vrr::Fullscreen);
        assert!(
            full.frame(t, APP, false),
            "on while an app covers the screen"
        );
        assert!(!full.frame(t, None, false));
        assert_eq!(full.deadline(), None);
        let mut off = Refresh::new(Vrr::Off);
        let (on, _) = frames(
            &mut off,
            t,
            Duration::from_millis(16),
            Duration::from_secs(2),
        );
        assert!(on.iter().all(|&o| !o));
    }
}
