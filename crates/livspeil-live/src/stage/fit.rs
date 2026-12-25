// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! An app's picture in a window whose size changes (D116).
//!
//! While the desktop takes a window from one size to another, its app's
//! picture goes with it: the content is laid out at one size and scaled to the
//! window. That size is a function of three: the window's now, the picture's,
//! and the one the picture was drawn for ([`laid_out_at`]). It makes the scale 1
//! where the picture is right as it is, and it has no steps: the picture only
//! jumps when the app's next one comes, or when it is not waited for any more.
//!
//! By hand a window is resized as fast as the app draws, or faster: then, and
//! at rest, the picture is at its own size, sharp.

use std::time::Duration;

use livspeil_desk::Size;
use livspeil_ui_core::Layer;
use livspeil_ui_layout::{Rect, Transform2D};

use crate::client::AppPicture;

/// How long the picture of a window that has arrived waits, scaled, for an app
/// that has not drawn for its new size. An app may have nothing to draw for it.
const LATE: Duration = Duration::from_secs(1);

/// The part of a window that shows an app's picture, below the title bar.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ContentBox {
    pub(crate) layer: Layer,
    pub(crate) picture: AppPicture,
    /// The height above it.
    pub(crate) title_bar: f32,
}

/// Why a window is seen at the size it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Sizing {
    /// It is the size it is to have.
    Rest,
    /// The desktop takes it to another size, or shows it at another than the
    /// one its app was asked for.
    Desktop,
    /// The pointer sets it.
    Hand,
}

/// How an app's picture fits its window.
#[derive(Clone, Copy, Debug)]
pub(super) struct Fit {
    content: ContentBox,
    /// The size of the content at which the picture was last seen at its own
    /// size: right for that, whatever it was drawn for.
    right_for: Option<Size>,
    /// The content is scaled.
    scaled: bool,
    /// Since when it is, at rest.
    late: Option<Duration>,
}

impl Fit {
    pub(super) fn new(content: ContentBox) -> Self {
        Fit {
            content,
            right_for: None,
            scaled: false,
            late: None,
        }
    }

    pub(super) fn layer(&self) -> Layer {
        self.content.layer
    }

    /// The window shows `content` now.
    pub(super) fn set(&mut self, content: ContentBox) {
        let (before, now) = (self.content.picture, content.picture);
        // The same picture, now for the size it has: an app of that size has
        // come back to it, and what was right for the other size still is.
        let same = before.size == now.size && now.size == now.drawn_for;
        if before != now && !same {
            self.right_for = None;
        }
        self.content = content;
    }

    /// Whether the picture waits for its app at rest: it must be asked for
    /// again as time goes on.
    pub(super) fn is_late(&self) -> bool {
        self.late.is_some()
    }

    /// The frame and the transform of the content, `now`, in a window of the
    /// size `window`. `None` when the picture is at its own size.
    pub(super) fn at(
        &mut self,
        now: Duration,
        window: Size,
        sizing: Sizing,
    ) -> Option<(Rect, Transform2D)> {
        let size = Size::new(
            window.width,
            (window.height - self.content.title_bar).max(1.0),
        );
        let waits = sizing == Sizing::Rest && self.scaled;
        let late = waits.then(|| self.late.unwrap_or(now));
        let follows = match sizing {
            Sizing::Hand => false,
            Sizing::Desktop => true,
            Sizing::Rest => late.is_some_and(|since| now.saturating_sub(since) < LATE),
        };
        let fit = follows.then(|| self.scaled_to(size)).flatten();
        self.scaled = fit.is_some();
        self.late = late.filter(|_| self.scaled);
        if fit.is_none() && sizing != Sizing::Desktop {
            self.right_for = Some(size);
        }
        fit
    }

    fn scaled_to(&self, size: Size) -> Option<(Rect, Transform2D)> {
        let picture = self.content.picture;
        let drawn_for = self.right_for.unwrap_or(picture.drawn_for);
        let laid = Size::new(
            laid_out_at(size.width, picture.size.width, drawn_for.width),
            laid_out_at(size.height, picture.size.height, drawn_for.height),
        );
        (laid != size && laid.is_valid()).then(|| {
            (
                Rect::new(0.0, 0.0, laid.width, laid.height),
                Transform2D::scale(size.width / laid.width, size.height / laid.height),
            )
        })
    }
}

/// How wide (or high) the content is laid out, to be scaled to `now`, for a
/// picture of the size `picture` that was drawn for `drawn_for`.
///
/// - Drawn as large as it was asked to be, it is scaled as a whole.
/// - Larger: its app draws no smaller. It is cut off at its own size, and
///   scaled only where the window is larger than the picture.
/// - Smaller: its app leaves a strip. From the size it was drawn for down to
///   its own the strip goes, and from there it is scaled.
fn laid_out_at(now: f32, picture: f32, drawn_for: f32) -> f32 {
    // An app is asked for whole pixels, and its window need not have them: less
    // than one is no difference.
    let size = if picture - drawn_for >= 1.0 {
        now.min(picture)
    } else {
        now.clamp(picture.min(drawn_for), picture.max(drawn_for))
    };
    // Nor is it worth losing the picture's sharpness for.
    if (size - now).abs() < 1.0 { now } else { size }
}

#[cfg(test)]
mod tests {
    use super::laid_out_at;

    /// The width a picture is seen at in content as wide as `now`.
    fn seen(now: f32, picture: f32, drawn_for: f32) -> f32 {
        picture * now / laid_out_at(now, picture, drawn_for)
    }

    #[test]
    fn a_picture_is_at_its_own_size_where_it_is_right_and_never_steps() {
        for (picture, drawn_for) in [
            (480.0, 480.0),
            (800.0, 700.0),
            (795.0, 800.0),
            // Asked for a size that is not whole, an app draws the next one.
            (1691.0, 1690.67),
            (1690.0, 1690.4),
            (400.0, 1900.0),
        ] {
            assert_eq!(seen(drawn_for, picture, drawn_for), picture);
            let mut last = seen(100.0, picture, drawn_for);
            for tenth in 1_001..20_000_u16 {
                let now = f32::from(tenth) / 10.0;
                let width = seen(now, picture, drawn_for);
                assert!(
                    (width - last).abs() < 1.7,
                    "{picture} for {drawn_for}: {last} to {width} at {now}"
                );
                last = width;
            }
        }
        // One that is followed fills its window, larger and smaller.
        assert_eq!(seen(900.0, 480.0, 480.0), 900.0);
        assert_eq!(seen(200.0, 480.0, 480.0), 200.0);
        assert!((seen(900.0, 1691.0, 1690.67) - 900.0).abs() < 1.0);
        // One that draws no smaller than 800 is cut off, not squeezed.
        assert_eq!(seen(460.0, 800.0, 700.0), 800.0);
        assert_eq!(seen(1000.0, 800.0, 700.0), 1000.0);
        // One of a fixed size stays as it is while the window comes to it.
        assert_eq!(seen(900.0, 400.0, 1900.0), 400.0);
    }
}
