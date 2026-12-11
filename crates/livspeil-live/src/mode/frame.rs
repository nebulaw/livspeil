// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where the Debug mode's parts are on the screen (A33): the Shell's mode
//! bar across the top, and under it, on a black ground, the stage and the
//! panels as cards [`GAP`] apart. The stage card holds the viewport bar on
//! top, the canvas, and the status strip at the bottom. One function
//! places them all, for drawing and for input alike.

use livspeil_ui_layout::{Dock, Rect, Size};
use livspeil_ui_widgets::DockView;

use super::shell::SHELL_BAR;
use super::viewport::VIEWPORT_BAR;

/// Between the cards, and around them but under the mode bar.
pub(super) const GAP: f32 = 8.0;

/// The cards' corner radius.
pub(super) const RADIUS: f32 = 12.0;

/// The status strip at the stage card's bottom.
pub(super) const STATUS: f32 = 28.0;

/// The parts' rectangles, in screen logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Frame {
    /// The mode bar.
    pub(super) shell: Rect,
    /// Under the bar: the dock's bounds (it insets its own margin).
    pub(super) body: Rect,
    /// The stage card.
    pub(super) stage: Rect,
    /// The viewport bar, the card's top.
    pub(super) bar: Rect,
    /// The canvas, between the bar and the status strip.
    pub(super) canvas: Rect,
    /// The status strip, the card's bottom.
    pub(super) status: Rect,
    /// How present the mode's parts are (0: Live, 1: open).
    pub(super) presence: f32,
}

/// The parts on a screen of `viewport` as `dock` draws them now: its
/// presence moves the mode bar, the margins, the bars in the stage card
/// and the panels together, so at 0 the canvas is the whole screen and at
/// 1 everything is in place.
#[must_use]
pub(super) fn frame(dock: &DockView, viewport: Size) -> Frame {
    at(
        &dock.shown_dock(),
        dock.shown_margin(),
        dock.presence(),
        viewport,
    )
}

/// The parts once `dock` is fully present: where a mode change is going.
#[must_use]
pub(super) fn settled(dock: &DockView, viewport: Size) -> Frame {
    at(dock.dock(), GAP, 1.0, viewport)
}

/// The parts with the dock laid out as `dock` with `margin`, at `presence`.
fn at(dock: &Dock, margin: f32, presence: f32, viewport: Size) -> Frame {
    let top = SHELL_BAR * presence;
    let shell = Rect::new(0.0, top - SHELL_BAR, viewport.width, SHELL_BAR);
    let body = Rect::new(0.0, top, viewport.width, (viewport.height - top).max(0.0));
    let inner = Rect::new(
        body.x + margin,
        body.y + margin,
        (body.width - 2.0 * margin).max(0.0),
        (body.height - 2.0 * margin).max(0.0),
    );
    let stage = dock.layout(inner).center;
    let (bar_h, status_h) = (VIEWPORT_BAR * presence, STATUS * presence);
    let bar = Rect::new(stage.x, stage.y, stage.width, bar_h);
    let status = Rect::new(
        stage.x,
        (stage.bottom() - status_h).max(bar.bottom()),
        stage.width,
        status_h,
    );
    let canvas = Rect::new(
        stage.x,
        bar.bottom(),
        stage.width.max(1.0),
        (stage.height - bar_h - status_h).max(1.0),
    );
    Frame {
        shell,
        body,
        stage,
        bar,
        canvas,
        status,
        presence,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use livspeil_ui_layout::DockSide;

    /// The parts tile the screen: the bar on top, the cards inside the
    /// margins with the gaps between them, the stage split into the
    /// viewport bar, the canvas and the status strip with nothing lost.
    #[test]
    fn the_parts_tile_the_screen() {
        let dock = Dock {
            right: Some(DockSide::new(380.0, 240.0)),
            bottom: Some(DockSide::new(160.0, 96.0)),
            gap: GAP,
            ..Dock::default()
        };
        let f = at(&dock, GAP, 1.0, Size::new(2560.0, 1440.0));
        assert_eq!(f.shell, Rect::new(0.0, 0.0, 2560.0, SHELL_BAR));
        assert_eq!(f.body, Rect::new(0.0, 44.0, 2560.0, 1396.0));
        // Right card 380 wide at the body's right, then the gap.
        assert_eq!(
            f.stage,
            Rect::new(8.0, 52.0, 2544.0 - 380.0 - 8.0, 1380.0 - 160.0 - 8.0)
        );
        assert_eq!(f.bar.y, f.stage.y);
        assert_eq!(f.canvas.y, f.bar.bottom());
        assert_eq!(f.status.y, f.canvas.bottom());
        assert_eq!(f.status.bottom(), f.stage.bottom());
        assert_eq!(f.canvas.width, f.stage.width);
    }

    /// Absent (Live mode, or the end of leaving), the canvas is the whole
    /// screen and the mode bar is above it; half-way, every part is half
    /// way.
    #[test]
    fn absent_the_canvas_is_the_screen() {
        let screen = Size::new(1280.0, 800.0);
        let f = at(&Dock::default(), 0.0, 0.0, screen);
        assert_eq!(f.canvas, Rect::new(0.0, 0.0, 1280.0, 800.0));
        assert_eq!(f.shell.bottom(), 0.0, "the bar above the screen");
        let half = at(&Dock::default(), GAP / 2.0, 0.5, screen);
        assert_eq!(half.shell.bottom(), SHELL_BAR / 2.0);
        assert_eq!(half.bar.height, VIEWPORT_BAR / 2.0);
        assert_eq!(half.status.height, STATUS / 2.0);
    }

    /// A screen too small for every part still gives a canvas, never a
    /// negative size.
    #[test]
    fn a_tiny_screen_keeps_a_canvas() {
        let f = at(&Dock::default(), GAP, 1.0, Size::new(10.0, 10.0));
        assert!(f.canvas.width >= 1.0 && f.canvas.height >= 1.0);
        assert!(f.body.width >= 0.0 && f.body.height >= 0.0);
    }
}
