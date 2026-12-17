// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The frame the UI drew last, kept for the wakes that have nothing new to
//! draw (an app's picture changed, the UI did not).

use livspeil_ui_core::App;

/// The last frame the UI drew, kept so a content wake can show its scene
/// again while the UI has nothing new to draw.
#[derive(Debug, Default)]
pub(super) struct RetainedFrame(Option<livspeil_ui_core::Frame>);

impl RetainedFrame {
    pub(super) fn replace(&mut self, frame: livspeil_ui_core::Frame) {
        self.0 = Some(frame);
    }

    /// The frame to put on the output: the retained one when only an app's
    /// picture changed, else one the UI draws now (`dt` seconds after the
    /// last). A content wake with nothing retained draws the UI.
    pub(super) fn take_or_draw(&mut self, app: &mut App, dt: f32) -> livspeil_ui_core::Frame {
        self.take_content(app).unwrap_or_else(|| app.draw_frame(dt))
    }

    /// Take the retained frame only for an external-picture wake. Leaving it
    /// in place when the UI is invalidated is important: a later normal draw
    /// owns the replacement, while a failed output attempt can retry the
    /// same scene without manufacturing a second copy.
    fn take_content(&mut self, app: &mut App) -> Option<livspeil_ui_core::Frame> {
        if app.needs_ui_frame() || !app.picture_frame_requested() {
            return None;
        }
        let frame = self.0.take()?;
        let _ = app.take_picture_frame_request();
        Some(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use livspeil_ui_core::{Damage, DamageTracker};

    #[test]
    fn content_wake_uses_retained_frame_without_drawing_the_app() {
        let mut app = App::new();
        let mut retained = RetainedFrame::default();
        retained.replace(livspeil_ui_core::Frame::default());
        app.request_picture_frame();

        let before = app.frame_count();
        let frame = retained
            .take_content(&mut app)
            .expect("content wake should use the retained frame");

        assert_eq!(frame, livspeil_ui_core::Frame::default());
        assert_eq!(app.frame_count(), before);
        assert!(!app.needs_frame());
    }

    #[test]
    fn a_content_wake_without_a_retained_frame_draws_the_ui() {
        let mut app = App::new();
        app.request_picture_frame();

        let _ = RetainedFrame::default().take_or_draw(&mut app, 1.0 / 60.0);

        assert_eq!(app.frame_count(), 1);
        assert!(!app.needs_frame(), "the wake was answered");
    }

    #[test]
    fn retained_scene_still_damages_a_changed_picture() {
        use livspeil_ui_core::{PaintCmd, Scene, SurfaceRun};
        use livspeil_ui_layout::{Corners, Rect, Size};
        use livspeil_ui_theme::Color;

        let scene = Scene {
            commands: vec![PaintCmd::Surface(SurfaceRun {
                element: livspeil_ui_core::ElementId(1),
                rect: Rect::new(10.0, 20.0, 300.0, 200.0),
                radii: Corners::default(),
                surface: livspeil_ui_core::SurfaceId(9),
                placeholder: Color::BLACK,
            })],
        };
        let mut damage = DamageTracker::new();
        let viewport = Size::new(800.0, 600.0);
        assert_eq!(damage.damage(&scene, viewport, |_| false), Damage::Full);
        let changed = damage.damage(&scene, viewport, |surface| {
            surface == livspeil_ui_core::SurfaceId(9)
        });

        assert!(!changed.is_empty(), "changed picture must reach damage");
    }

    #[test]
    fn ui_invalidation_keeps_content_wake_on_the_normal_frame_path() {
        let mut app = App::new();
        let mut retained = RetainedFrame::default();
        retained.replace(livspeil_ui_core::Frame::default());
        app.request_picture_frame();
        app.request_frame();

        assert!(retained.take_content(&mut app).is_none());
        assert!(app.needs_ui_frame());
        assert_eq!(app.frame_count(), 0);

        let frame = app.draw_frame(1.0 / 60.0);
        assert_eq!(app.frame_count(), 1);
        retained.replace(frame);
    }
}
