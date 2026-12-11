// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where the Debug mode's parts are on the screen (A33): the Shell's mode
//! bar across the top, and under it, on a black ground, the stage and the
//! panels as cards [`GAP`] apart. The stage card holds the viewport bar on
//! top, the canvas, and the status strip at the bottom. One function
//! places them all, for drawing and for input alike.

use livspeil_ui_layout::{Dock, Rect, Size};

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
    /// Under the bar, inside the margins: where the dock lays out.
    pub(super) body: Rect,
    /// The stage card.
    pub(super) stage: Rect,
    /// The viewport bar, the card's top.
    pub(super) bar: Rect,
    /// The canvas, between the bar and the status strip.
    pub(super) canvas: Rect,
    /// The status strip, the card's bottom.
    pub(super) status: Rect,
}

/// The parts on a screen of `viewport`, beside `dock`'s panels.
#[must_use]
pub(super) fn frame(dock: &Dock, viewport: Size) -> Frame {
    let shell = Rect::new(0.0, 0.0, viewport.width, SHELL_BAR);
    let body = Rect::new(
        GAP,
        SHELL_BAR,
        (viewport.width - 2.0 * GAP).max(0.0),
        (viewport.height - SHELL_BAR - GAP).max(0.0),
    );
    let stage = dock.layout(body).center;
    let bar = Rect::new(stage.x, stage.y, stage.width, VIEWPORT_BAR);
    let status = Rect::new(
        stage.x,
        (stage.bottom() - STATUS).max(bar.bottom()),
        stage.width,
        STATUS,
    );
    let canvas = Rect::new(
        stage.x,
        bar.bottom(),
        stage.width.max(1.0),
        (stage.height - VIEWPORT_BAR - STATUS).max(1.0),
    );
    Frame {
        shell,
        body,
        stage,
        bar,
        canvas,
        status,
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
        let f = frame(&dock, Size::new(2560.0, 1440.0));
        assert_eq!(f.shell, Rect::new(0.0, 0.0, 2560.0, SHELL_BAR));
        assert_eq!(f.body, Rect::new(8.0, 44.0, 2544.0, 1388.0));
        // Right card 380 wide at the body's right, then the gap.
        assert_eq!(
            f.stage,
            Rect::new(8.0, 44.0, 2544.0 - 380.0 - 8.0, 1388.0 - 160.0 - 8.0)
        );
        assert_eq!(f.bar.y, f.stage.y);
        assert_eq!(f.canvas.y, f.bar.bottom());
        assert_eq!(f.status.y, f.canvas.bottom());
        assert_eq!(f.status.bottom(), f.stage.bottom());
        assert_eq!(f.canvas.width, f.stage.width);
    }

    /// A screen too small for every part still gives a canvas, never a
    /// negative size.
    #[test]
    fn a_tiny_screen_keeps_a_canvas() {
        let f = frame(&Dock::default(), Size::new(10.0, 10.0));
        assert!(f.canvas.width >= 1.0 && f.canvas.height >= 1.0);
        assert!(f.body.width >= 0.0 && f.body.height >= 0.0);
    }
}
