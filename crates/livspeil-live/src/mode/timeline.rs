// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Debug mode's frame timeline (A29 slice 2): one mark per frame, kept
//! only while the mode is open, drawn as bars in the bottom panel.
//!
//! The host that owns the frame loop records the marks. The seat's session
//! host knows the most (the work, composed or scanned out, the damaged
//! share, vblanks missed) and claims the timeline ([`Timeline::claim`]);
//! elsewhere the mode's own per-frame tick records the frame interval.
//! The record is bounded; closed, nothing is recorded and it is empty.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use livspeil_ui_core::{Damage, Element, Render, ViewContext, div, text};
use livspeil_ui_layout::Size;
use livspeil_ui_layout::style::{
    AlignItems, Dimension, JustifyContent, LengthPercentageAuto, Position,
};

/// Frames kept: ten seconds at 60 Hz.
const CAPACITY: usize = 600;
/// A frame longer than this many budgets is slow.
const SLOW: f64 = 1.5;
/// The budget when no host said (60 Hz).
const DEFAULT_BUDGET: Duration = Duration::from_micros(16_667);

/// How a frame reached the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawn {
    /// Live composed it.
    Composed,
    /// An app's buffer was shown as it is.
    Scanout,
    /// Nothing visible changed: the screen kept what it showed.
    Kept,
}

/// One frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameMark {
    /// Since the previous frame.
    pub interval: Duration,
    /// Spent on the UI thread building and submitting it, when known.
    pub work: Option<Duration>,
    /// Of `work`, the part spent composing and submitting it to the screen
    /// (the rest built the UI and found the damage), when known.
    pub compose: Option<Duration>,
    /// How it reached the screen, when known.
    pub drawn: Option<Drawn>,
    /// The share of the screen it redrew (0 to 1), when known.
    pub damaged: Option<f32>,
    /// Vblanks missed since the previous frame.
    pub missed: u32,
}

impl FrameMark {
    /// A frame known only by its interval.
    #[must_use]
    pub fn interval(interval: Duration) -> Self {
        FrameMark {
            interval,
            work: None,
            compose: None,
            drawn: None,
            damaged: None,
            missed: 0,
        }
    }
}

#[derive(Debug, Default)]
struct Inner {
    recording: bool,
    /// Frozen: the record holds still.
    paused: bool,
    claimed: bool,
    budget: Option<Duration>,
    frames: VecDeque<FrameMark>,
    /// Changes with every mark, so the panel redraws only when it changed.
    revision: u64,
}

/// The frame record, shared by the mode and the host: cheap to clone.
#[derive(Clone, Debug, Default)]
pub struct Timeline(Rc<RefCell<Inner>>);

impl Timeline {
    /// The host records the frames itself: the mode's own tick does not.
    pub fn claim(&self) {
        self.0.borrow_mut().claimed = true;
    }

    /// The refresh interval frames are measured against.
    pub fn set_budget(&self, budget: Duration) {
        self.0.borrow_mut().budget = (!budget.is_zero()).then_some(budget);
    }

    /// Whether marks are wanted (the Debug mode is open).
    #[must_use]
    pub fn recording(&self) -> bool {
        self.0.borrow().recording
    }

    /// Record a frame; ignored while the mode is closed.
    pub fn push(&self, mark: FrameMark) {
        let mut inner = self.0.borrow_mut();
        if !inner.recording || inner.paused {
            return;
        }
        if inner.frames.len() == CAPACITY {
            inner.frames.pop_front();
        }
        inner.frames.push_back(mark);
        inner.revision += 1;
    }

    /// Frames recorded.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.borrow().frames.len()
    }

    /// Whether none are.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Start or stop recording; what was recorded goes either way.
    pub(super) fn set_recording(&self, on: bool) {
        let mut inner = self.0.borrow_mut();
        inner.recording = on;
        inner.paused = false;
        inner.frames.clear();
        inner.revision += 1;
    }

    /// Hold the record still (the Debug mode's Freeze), or go on.
    pub(super) fn pause(&self, paused: bool) {
        self.0.borrow_mut().paused = paused;
    }

    /// The mode's own tick saw a frame `dt` seconds after the last.
    pub(super) fn tick(&self, dt: f32) {
        if !self.0.borrow().claimed && dt > 0.0 {
            self.push(FrameMark::interval(Duration::from_secs_f32(dt)));
        }
    }

    pub(super) fn revision(&self) -> u64 {
        self.0.borrow().revision
    }
}

/// The share of a `viewport` that `damage` covers (overlaps counted once
/// each, so an upper bound), 0 to 1.
#[must_use]
pub fn damaged_share(damage: &Damage, viewport: Size) -> f32 {
    let screen = (viewport.width * viewport.height).max(1.0);
    match damage {
        Damage::Full => 1.0,
        Damage::Rects(rects) => {
            (rects.iter().map(|r| r.width * r.height).sum::<f32>() / screen).clamp(0.0, 1.0)
        }
    }
}

/// What the marks say, in one line.
fn summary(frames: &VecDeque<FrameMark>, budget: Duration) -> String {
    if frames.is_empty() {
        return "No frames yet".to_owned();
    }
    let mut intervals: Vec<Duration> = frames.iter().map(|f| f.interval).collect();
    intervals.sort_unstable();
    let at = |q: f64| {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let i = ((intervals.len() - 1) as f64 * q).round() as usize;
        intervals[i].as_secs_f64() * 1e3
    };
    let slow = frames.iter().filter(|f| is_slow(f, budget)).count();
    let missed: u32 = frames.iter().map(|f| f.missed).sum();
    let mut line = format!(
        "{} frames   interval p50 {:.1} ms   p99 {:.1} ms   budget {:.1} ms   slow {slow}",
        frames.len(),
        at(0.5),
        at(0.99),
        budget.as_secs_f64() * 1e3,
    );
    if frames.iter().any(|f| f.drawn.is_some()) {
        let scanout = frames
            .iter()
            .filter(|f| f.drawn == Some(Drawn::Scanout))
            .count();
        line.push_str(&format!("   missed vblanks {missed}   scanout {scanout}"));
    }
    line
}

fn is_slow(frame: &FrameMark, budget: Duration) -> bool {
    frame.interval.as_secs_f64() > budget.as_secs_f64() * SLOW
}

/// The bottom panel: the summary over the plot. The plot fills what the
/// panel leaves under the summary, and its width holds the whole record,
/// one slot a frame, newest at the right (an emptier record fills from
/// the right). A bar's height is the frame's interval, as a share of the
/// plot (the line is the budget, at half); its lower part is the work,
/// when known. Slow frames are bright, scanned out ones hollow, kept ones
/// low, and one that missed a vblank is the danger colour. Sizes are
/// shares, so the plot fits any panel without measuring it.
pub(super) struct TimelinePanel {
    pub(super) timeline: Timeline,
}

/// The plot's least height.
const PLOT_MIN: f32 = 24.0;

/// A kept frame's height: a mark on the floor, as a share of the plot.
const KEPT: f32 = 0.02;

impl Render for TimelinePanel {
    fn render(&mut self, cx: &mut ViewContext<'_, Self>) -> Element {
        let colors = *cx.theme().colors();
        let inner = self.timeline.0.borrow();
        let budget = inner.budget.unwrap_or(DEFAULT_BUDGET);
        // Twice the budget fills the plot.
        let share = |d: Duration| (d.as_secs_f32() / (2.0 * budget.as_secs_f32())).clamp(0.0, 1.0);
        #[allow(clippy::cast_precision_loss)]
        let slot = 1.0 / CAPACITY as f32;
        let bars = inner.frames.iter().map(|f| {
            let slow = is_slow(f, budget);
            let h = if f.drawn == Some(Drawn::Kept) {
                KEPT
            } else {
                share(f.interval).max(KEPT)
            };
            // Steady frames stay quiet; slow ones stand out.
            let (tone, alpha) = if f.missed > 0 {
                (colors.danger, 1.0)
            } else if slow {
                (colors.text_primary, 1.0)
            } else {
                (colors.text_tertiary, 0.5)
            };
            let mut bar = div().flex_col().style(move |s| {
                s.flex_shrink = 0.0;
                s.size.width = Dimension::percent(slot);
                s.size.height = Dimension::percent(h);
                s.justify_content = JustifyContent::FLEX_END;
            });
            bar = if f.drawn == Some(Drawn::Scanout) {
                bar.border(1.0, tone.with_alpha(alpha))
            } else {
                // With the work drawn inside, the rest of the interval is
                // fainter.
                bar.bg(tone.with_alpha(alpha * if f.work.is_some() { 0.45 } else { 1.0 }))
            };
            // The work, as a share of the bar.
            if let Some(work) = f.work.filter(|_| f.drawn != Some(Drawn::Kept)) {
                let w = (share(work) / h).clamp(0.0, 1.0);
                bar = bar.child(div().bg(tone.with_alpha(alpha)).style(move |s| {
                    s.size.width = Dimension::percent(1.0);
                    s.size.height = Dimension::percent(w);
                }));
            }
            bar
        });
        let plot = div()
            .name("debug-timeline-plot")
            .w_full()
            .grow()
            .clip()
            .flex_row()
            .style(|s| {
                s.min_size.height = LengthPercentageAuto::length(PLOT_MIN);
                s.align_items = AlignItems::FLEX_END;
                s.justify_content = JustifyContent::FLEX_END;
            })
            .children(bars)
            .child(
                div()
                    .key("budget")
                    .name("debug-timeline-budget")
                    .bg(colors.edge_unfocused)
                    .hit_test(false)
                    .style(|s| {
                        s.position = Position::Absolute;
                        s.inset.left = LengthPercentageAuto::length(0.0);
                        s.inset.top = LengthPercentageAuto::percent(0.5);
                        s.size.width = Dimension::percent(1.0);
                        s.size.height = Dimension::length(1.0);
                    }),
            );
        div()
            .name("debug-timeline")
            .w_full()
            .h_full()
            .flex_col()
            .gap(8.0)
            .px(16.0)
            .py(10.0)
            .child(
                text(summary(&inner.frames, budget))
                    .name("debug-timeline-summary")
                    .font_size(12.0)
                    .text_color(colors.text_secondary)
                    .truncate(),
            )
            .child(plot)
    }
}

/// The record for a saved report (the Debug mode's Save): the summary,
/// then every frame, oldest first, in milliseconds.
impl livspeil_inspect::Inspect for Timeline {
    fn inspect(&self, out: &mut livspeil_inspect::Inspector<'_>) {
        let inner = self.0.borrow();
        let budget = inner.budget.unwrap_or(DEFAULT_BUDGET);
        out.row("summary", summary(&inner.frames, budget));
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        for (i, f) in inner.frames.iter().enumerate() {
            let mut line = format!("interval {:.2}", ms(f.interval));
            if let Some(work) = f.work {
                line.push_str(&format!("  work {:.2}", ms(work)));
            }
            if let Some(compose) = f.compose {
                line.push_str(&format!("  compose {:.2}", ms(compose)));
            }
            if let Some(drawn) = f.drawn {
                line.push_str(&format!("  {drawn:?}"));
            }
            if let Some(damaged) = f.damaged {
                line.push_str(&format!("  damaged {:.1}%", damaged * 100.0));
            }
            if f.missed > 0 {
                line.push_str(&format!("  missed {}", f.missed));
            }
            out.row(&format!("frame {i}"), line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use livspeil_ui_layout::Rect;

    /// The saved record: a summary row, then one row per frame with what
    /// the host measured (where the time went: building or composing).
    #[test]
    fn the_saved_record_lists_every_frame_with_its_costs() {
        let t = Timeline::default();
        t.set_recording(true);
        t.push(FrameMark::interval(Duration::from_millis(16)));
        t.push(FrameMark {
            interval: Duration::from_micros(6_061),
            work: Some(Duration::from_micros(4_500)),
            compose: Some(Duration::from_micros(4_000)),
            drawn: Some(Drawn::Composed),
            damaged: Some(0.25),
            missed: 2,
        });
        let saved = livspeil_inspect::Inspection::of(&t);
        let lines: Vec<String> = saved
            .rows()
            .iter()
            .map(|r| format!("{} {}", r.label, r.value))
            .collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("summary 2 frames"), "{}", lines[0]);
        assert!(
            lines[1].starts_with("frame 0 interval 16.00"),
            "{}",
            lines[1]
        );
        let last = &lines[2];
        for part in [
            "frame 1",
            "interval 6.06",
            "work 4.50",
            "compose 4.00",
            "Composed",
            "damaged 25.0%",
            "missed 2",
        ] {
            assert!(last.contains(part), "{part} in {last}");
        }
    }

    #[test]
    fn records_only_while_open_and_keeps_a_bounded_record() {
        let t = Timeline::default();
        t.push(FrameMark::interval(Duration::from_millis(16)));
        assert!(t.is_empty(), "closed: nothing");
        t.set_recording(true);
        for _ in 0..CAPACITY + 10 {
            t.push(FrameMark::interval(Duration::from_millis(16)));
        }
        assert_eq!(t.len(), CAPACITY);
        t.set_recording(false);
        assert!(t.is_empty(), "closing forgets");
    }

    #[test]
    fn a_host_that_claims_it_silences_the_mode_tick() {
        let t = Timeline::default();
        t.set_recording(true);
        t.tick(0.016);
        assert_eq!(t.len(), 1);
        t.claim();
        t.tick(0.016);
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn the_damaged_share_is_bounded() {
        let screen = Size::new(100.0, 100.0);
        assert!((damaged_share(&Damage::Full, screen) - 1.0).abs() < 1e-6);
        let half = Damage::Rects(vec![Rect::new(0.0, 0.0, 50.0, 100.0)]);
        assert!((damaged_share(&half, screen) - 0.5).abs() < 1e-6);
        let over = Damage::Rects(vec![Rect::new(0.0, 0.0, 100.0, 100.0); 3]);
        assert!((damaged_share(&over, screen) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn the_summary_counts_slow_frames() {
        let budget = Duration::from_micros(16_667);
        let mut frames: VecDeque<FrameMark> = (0..9)
            .map(|_| FrameMark::interval(Duration::from_millis(16)))
            .collect();
        frames.push_back(FrameMark::interval(Duration::from_millis(50)));
        let line = summary(&frames, budget);
        assert!(line.starts_with("10 frames"), "{line}");
        assert!(line.contains("slow 1"), "{line}");
        assert!(!line.contains("scanout"), "unknown without a host: {line}");
    }
}
