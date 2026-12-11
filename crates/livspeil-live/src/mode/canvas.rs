// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Debug canvas's view (A29): how the stage, a frame on the canvas, is
//! looked at. It is fit to the canvas until the person zooms or pans, then
//! free; either way the frame stays reachable. The view is only how the
//! frame is drawn: no client ever learns of it.
//!
//! All of it is in screen coordinates: `area` is the canvas on the screen,
//! `stage` the frame's own size, and a [`Canvas`] maps the frame's points
//! to the screen.

use livspeil_ui_core::{App, Model, View};
use livspeil_ui_layout::{Canvas, DockEdge, Point, Rect, Size, Vec2};
use livspeil_ui_widgets::DockView;

/// Space kept around a fitted frame.
const MARGIN: f32 = 24.0;
/// Smallest zoom.
pub(super) const MIN_ZOOM: f32 = 0.1;
/// Largest zoom.
pub(super) const MAX_ZOOM: f32 = 8.0;
/// So much of the frame stays in the canvas, however far it is panned.
const KEEP: f32 = 48.0;
/// One zoom step from the keys.
pub(super) const STEP: f32 = 1.25;

/// How the frame is placed on the canvas.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Framing {
    /// Fit to the canvas, following it when it changes size.
    #[default]
    Fit,
    /// Where the person zoomed and panned it.
    Free(Canvas),
}

/// The view as the Debug mode keeps it: the framing, and whether the
/// latest change follows a gesture (drawn at once) or a command (animated).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Look {
    pub(super) framing: Framing,
    pub(super) instant: bool,
}

/// The canvas on a screen of `viewport` beside `dock`'s panels, under the
/// header and the bar.
#[must_use]
pub(super) fn area(app: &App, dock: View<DockView>, viewport: Size) -> Rect {
    let dock = dock.read(app);
    let (right, bottom) = (
        dock.shown_size(DockEdge::Right),
        dock.shown_size(DockEdge::Bottom),
    );
    // Under the header and the bar.
    let top = super::DEBUG_TOP + super::viewport::VIEWPORT_BAR;
    Rect::new(
        0.0,
        top,
        (viewport.width - right).max(1.0),
        (viewport.height - top - bottom).max(1.0),
    )
}

/// Change the view of a frame of `stage`: `f` gets the framing, the
/// canvas's area and the frame's size. `instant` when a gesture drives it.
pub(super) fn change(
    app: &mut App,
    look: Model<Look>,
    dock: View<DockView>,
    stage: Size,
    instant: bool,
    f: impl FnOnce(&mut Framing, Rect, Size),
) {
    let area = area(app, dock, app.viewport());
    look.update(app, |look, cx| {
        let before = *look;
        f(&mut look.framing, area, stage);
        look.instant = instant;
        if *look != before {
            cx.notify();
        }
    });
}

/// The canvas that fits `stage` in `area`, centred, with a margin.
#[must_use]
pub(super) fn fit(area: Rect, stage: Size) -> Canvas {
    let (w, h) = (stage.width.max(1.0), stage.height.max(1.0));
    let zoom = ((area.width - 2.0 * MARGIN) / w)
        .min((area.height - 2.0 * MARGIN) / h)
        .clamp(MIN_ZOOM, MAX_ZOOM);
    Canvas {
        pan: Vec2::new(
            area.x + (area.width - w * zoom) / 2.0,
            area.y + (area.height - h * zoom) / 2.0,
        ),
        zoom,
        min_zoom: MIN_ZOOM,
        max_zoom: MAX_ZOOM,
    }
}

impl Framing {
    /// The canvas this framing gives in `area`.
    #[must_use]
    pub(super) fn canvas(&self, area: Rect, stage: Size) -> Canvas {
        match self {
            Framing::Fit => fit(area, stage),
            Framing::Free(canvas) => kept(*canvas, area, stage),
        }
    }

    /// Zoom by `factor` about `anchor` (a screen point).
    pub(super) fn zoom_at(&mut self, area: Rect, stage: Size, anchor: Point, factor: f32) {
        let mut canvas = self.canvas(area, stage);
        canvas.zoom_at(anchor, factor);
        *self = Framing::Free(kept(canvas, area, stage));
    }

    /// Move the frame by `delta` on the screen.
    pub(super) fn pan_by(&mut self, area: Rect, stage: Size, delta: Vec2) {
        let mut canvas = self.canvas(area, stage);
        canvas.pan_by(delta);
        *self = Framing::Free(kept(canvas, area, stage));
    }

    /// One frame pixel to one screen pixel, about the canvas's centre.
    pub(super) fn actual_size(&mut self, area: Rect, stage: Size) {
        let canvas = self.canvas(area, stage);
        let centre = Point::new(area.x + area.width / 2.0, area.y + area.height / 2.0);
        self.zoom_at(area, stage, centre, 1.0 / canvas.zoom);
    }

    /// The zoom shown in `area`.
    #[must_use]
    pub(super) fn zoom(&self, area: Rect, stage: Size) -> f32 {
        self.canvas(area, stage).zoom
    }
}

/// `canvas` with its pan limited so at least [`KEEP`] pixels of the frame
/// (or all of it, when smaller) stay inside `area`.
fn kept(mut canvas: Canvas, area: Rect, stage: Size) -> Canvas {
    let keep = |pan: f32, size: f32, from: f32, length: f32| {
        let keep = KEEP.min(size);
        pan.clamp(from + keep - size, from + length - keep)
    };
    let (w, h) = (stage.width * canvas.zoom, stage.height * canvas.zoom);
    canvas.pan = Vec2::new(
        keep(canvas.pan.x, w, area.x, area.width),
        keep(canvas.pan.y, h, area.y, area.height),
    );
    canvas
}

/// The scale and translation of an element covering `stage` at the
/// origin, scaled about its centre (as elements are), that draw it as
/// `canvas` does.
#[must_use]
pub(super) fn transform(canvas: Canvas, stage: Size) -> (f32, Vec2) {
    let s = canvas.zoom;
    let centre = Vec2::new(stage.width / 2.0, stage.height / 2.0);
    (s, canvas.pan - centre * (1.0 - s))
}

/// The frame's rectangle on the screen.
#[must_use]
pub(super) fn frame(canvas: Canvas, stage: Size) -> Rect {
    Rect::new(
        canvas.pan.x,
        canvas.pan.y,
        stage.width * canvas.zoom,
        stage.height * canvas.zoom,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAGE: Size = Size::new(2560.0, 1440.0);

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn fit_centres_the_whole_frame_with_a_margin() {
        let area = Rect::new(0.0, 56.0, 2180.0, 1384.0);
        let c = fit(area, STAGE);
        let f = frame(c, STAGE);
        assert!(near(c.zoom, (2180.0 - 48.0) / 2560.0), "{}", c.zoom);
        assert!(f.x >= area.x + MARGIN - 1e-3 && f.y >= area.y + MARGIN - 1e-3);
        assert!(f.x + f.width <= area.x + area.width - MARGIN + 1e-3);
        assert!(f.y + f.height <= area.y + area.height - MARGIN + 1e-3);
        assert!(near(f.x - area.x, area.x + area.width - (f.x + f.width)));
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let area = Rect::new(0.0, 56.0, 2180.0, 1384.0);
        let mut framing = Framing::Fit;
        let anchor = Point::new(700.0, 500.0);
        let before = framing.canvas(area, STAGE).to_canvas(anchor);
        framing.zoom_at(area, STAGE, anchor, 1.5);
        let after = framing.canvas(area, STAGE);
        assert!(matches!(framing, Framing::Free(_)));
        let p = after.to_canvas(anchor);
        assert!(near(p.x, before.x) && near(p.y, before.y));
        framing.zoom_at(area, STAGE, anchor, 1000.0);
        assert!(near(framing.zoom(area, STAGE), MAX_ZOOM));
    }

    #[test]
    fn a_pan_never_loses_the_frame() {
        let area = Rect::new(0.0, 56.0, 1000.0, 700.0);
        let mut framing = Framing::Fit;
        framing.pan_by(area, STAGE, Vec2::new(-1e6, 1e6));
        let f = frame(framing.canvas(area, STAGE), STAGE);
        assert!(near(f.x + f.width, area.x + KEEP), "{f:?}");
        assert!(near(f.y, area.y + area.height - KEEP), "{f:?}");
    }

    #[test]
    fn actual_size_is_one_to_one_about_the_centre() {
        let area = Rect::new(0.0, 56.0, 1000.0, 700.0);
        let mut framing = Framing::Fit;
        let centre = Point::new(500.0, 406.0);
        let before = framing.canvas(area, STAGE).to_canvas(centre);
        framing.actual_size(area, STAGE);
        let c = framing.canvas(area, STAGE);
        assert!(near(c.zoom, 1.0));
        let p = c.to_canvas(centre);
        assert!(near(p.x, before.x) && near(p.y, before.y));
    }

    #[test]
    fn the_element_transform_draws_the_frame_where_the_canvas_does() {
        let c = fit(Rect::new(0.0, 56.0, 2180.0, 1384.0), STAGE);
        let (s, t) = transform(c, STAGE);
        let centre = Vec2::new(STAGE.width / 2.0, STAGE.height / 2.0);
        for p in [
            Vec2::ZERO,
            Vec2::new(STAGE.width, STAGE.height),
            Vec2::new(100.0, 900.0),
        ] {
            let drawn = centre + (p - centre) * s + t;
            let want = c.to_view(Point::new(p.x, p.y));
            assert!(near(drawn.x, want.x) && near(drawn.y, want.y));
        }
    }
}
