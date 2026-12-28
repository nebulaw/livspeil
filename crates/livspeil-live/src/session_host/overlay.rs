// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Debug mode's Show damage switch on the seat (A28j): each frame's
//! damage is tinted on top of what the frame draws.
//!
//! The tint shows the damage computed from the desktop's own scene, so it
//! never feeds itself. The tint drawn last frame is in this frame's damage
//! (so it is drawn over, and the screen never keeps a stale tint), and the
//! same erases it once the switch is off. The quads go after the scene's
//! own commands for the frame and are taken off again afterwards, like the
//! windowed host's HUD; nothing is copied.

use livspeil_ui_core::{Border, Damage, ElementId, Fill, PaintCmd, Quad};
use livspeil_ui_layout::{Corners, Rect, Size};
use livspeil_ui_theme::Color;

/// What to push to the damage history this frame, and the tint to draw:
/// `changed` with last frame's tint `last` added (to draw over it), and
/// `changed`'s rectangles as the new tint when `show`.
pub(super) fn damage_with_tint(
    changed: Damage,
    last: &[Rect],
    show: bool,
    viewport: Size,
) -> (Damage, Vec<Rect>) {
    let tint = if show {
        match &changed {
            Damage::Full => vec![Rect::new(0.0, 0.0, viewport.width, viewport.height)],
            Damage::Rects(rects) => rects.clone(),
        }
    } else {
        Vec::new()
    };
    let pushed = if last.is_empty() {
        changed
    } else {
        changed.union(&Damage::Rects(last.to_vec()), viewport)
    };
    (pushed, tint)
}

/// The tint's paint commands: a light neutral wash with an edge (D84: no
/// hue, even for a debug overlay).
pub(super) fn tint_commands(tint: &[Rect]) -> impl Iterator<Item = PaintCmd> + '_ {
    tint.iter().map(|rect| {
        PaintCmd::Quad(Quad {
            element: ElementId::ROOT,
            rect: *rect,
            radii: Corners::all(0.0),
            corners: livspeil_ui_core::CornerShape::Continuous,
            fill: Some(Fill::Solid(Color::WHITE.with_alpha(0.12))),
            border: Some(Border {
                width: 1.0,
                color: Color::WHITE.with_alpha(0.5),
            }),
            shadow: None,
            material: None,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: Size = Size::new(800.0, 600.0);

    #[test]
    fn the_tint_is_drawn_over_next_frame_and_erased_when_off() {
        let a = Rect::new(10.0, 10.0, 50.0, 50.0);
        let b = Rect::new(300.0, 300.0, 20.0, 20.0);
        let (pushed, tint) = damage_with_tint(Damage::Rects(vec![a]), &[], true, VIEW);
        assert_eq!(pushed, Damage::Rects(vec![a]));
        assert_eq!(tint, [a]);
        // Next frame: b changed; a's tint is drawn over too, b is tinted.
        let (pushed, tint) = damage_with_tint(Damage::Rects(vec![b]), &tint, true, VIEW);
        let Damage::Rects(rects) = pushed else {
            panic!("rects")
        };
        let covers = |want: Rect| rects.iter().any(|r| r.union(&want) == *r);
        assert!(covers(a) && covers(b), "{rects:?}");
        assert_eq!(tint, [b], "the tint is only what changed");
        // Switched off: nothing changed, but b's tint is erased.
        let (pushed, tint) = damage_with_tint(Damage::Rects(vec![]), &tint, false, VIEW);
        assert_eq!(pushed, Damage::Rects(vec![b]));
        assert!(tint.is_empty());
        // And then nothing.
        let (pushed, _) = damage_with_tint(Damage::Rects(vec![]), &tint, false, VIEW);
        assert!(pushed.is_empty());
    }
}
