// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where everything of the dock is: numbers in, rectangles out.
//!
//! Closed, it is one row however long, and its icons get smaller before it is
//! wider than the screen. Expanded, the board stands on the row and is always
//! as large, whatever is in the row; what is longer than the board wraps into
//! rows on the same columns.

use livspeil_ui_layout::{Rect, Size};
use livspeil_ui_theme::DockStyle;

/// The least space between the dock and the sides of the screen.
const SIDE: f32 = 16.0;
/// How wide the place of a line between two parts of the row is, for an icon
/// of 1.
const LINE: f32 = 0.34;
/// An icon is never smaller, however many there are.
const LEAST: f32 = 4.0;

/// How many of each there are in the row, from left to right.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) tools: usize,
    pub(crate) kept: usize,
    pub(crate) open: usize,
}

impl Counts {
    fn all(self) -> usize {
        self.tools + self.kept + self.open
    }
}

/// Where the dock is, on the screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Plan {
    /// All of it: the row, and the board on it.
    pub(crate) plate: Rect,
    /// The part of the plate that the row has.
    pub(crate) row: Rect,
    /// The part of the plate that the board has; empty when it is closed.
    pub(crate) board: Rect,
    /// The icons of the row, in its order.
    pub(crate) icons: Vec<Rect>,
    /// The lines between its parts.
    pub(crate) lines: Vec<Rect>,
    /// From one icon to the next, on the row and on the board.
    pub(crate) pitch: f32,
    /// Icons in a row of the board.
    pub(crate) columns: usize,
}

/// Where the dock is on a screen of `size`, `top` of which is the menubar's.
#[allow(clippy::cast_precision_loss)] // a few hundred icons at most
pub(crate) fn plan(
    style: &DockStyle,
    size: Size,
    top: f32,
    counts: Counts,
    expanded: bool,
) -> Plan {
    let n = counts.all();
    let parts = [counts.tools, counts.kept, counts.open];
    let breaks = parts.iter().filter(|n| **n > 0).count().saturating_sub(1);
    let length = |icon: f32, gap: f32| n as f32 * (icon + gap) + breaks as f32 * icon * LINE;

    // All of it gets smaller together.
    let full = length(style.icon_size, style.gap) + 2.0 * (style.pad - style.gap / 2.0);
    let fits = ((size.width - 2.0 * SIDE) / full.max(1.0)).min(1.0);
    let scale = if expanded {
        1.0
    } else {
        fits.max(LEAST / style.icon_size)
    };
    let (icon, gap, pad) = (
        style.icon_size * scale,
        style.gap * scale,
        style.pad * scale,
    );
    // Around the cells, which are the icons with half a gap on each side.
    let edge = pad - gap / 2.0;
    let pitch = icon + gap;

    let most = ((size.width - 2.0 * (SIDE + edge)) / pitch)
        .floor()
        .max(1.0);
    let columns = (most as usize).min(style.columns).max(counts.tools);
    let wide = columns as f32 * pitch;
    let one = !expanded || length(icon, gap) <= wide;
    let deep = if one { 1 } else { n.div_ceil(columns) };
    let across = if one { length(icon, gap) } else { wide };
    let row_height = deep as f32 * pitch - gap + 2.0 * pad;
    let row_width = across + 2.0 * edge;

    let bottom = size.height - style.margin;
    let free = bottom - row_height - top - style.margin - 2.0 * edge;
    let rows = (free / pitch).floor().clamp(1.0, style.rows as f32);
    let board_height = if expanded {
        rows * pitch + 2.0 * edge
    } else {
        0.0
    };
    let board_width = if expanded { wide + 2.0 * edge } else { 0.0 };

    let width = row_width.max(board_width);
    let plate = Rect::new(
        ((size.width - width) / 2.0).round(),
        bottom - row_height - board_height,
        width,
        row_height + board_height,
    );
    let row = Rect::new(plate.x, bottom - row_height, width, row_height);
    let board = Rect::new(plate.x, plate.y, width, board_height);

    // On a whole pixel whatever stands on it, so that nothing moves by a part
    // of one when it is expanded.
    let left = ((size.width - row_width) / 2.0).round() + edge;
    let first = row.y + pad;
    let (mut icons, mut lines) = (Vec::with_capacity(n), Vec::new());
    if one {
        let mut x = left;
        for (i, count) in parts.into_iter().filter(|n| *n > 0).enumerate() {
            if i > 0 {
                lines.push(Rect::new((x + icon * LINE / 2.0).round(), first, 1.0, icon));
                x += icon * LINE;
            }
            for _ in 0..count {
                icons.push(Rect::new(x + gap / 2.0, first, icon, icon));
                x += pitch;
            }
        }
    } else {
        icons.extend((0..n).map(|i| {
            // The tools stay at the start of the lowest row, where the closed
            // dock has them, and the last apps go on after them.
            let (row, column) = match i.checked_sub(counts.tools) {
                None => (deep - 1, i),
                Some(app) if app / columns == deep - 1 => (deep - 1, app % columns + counts.tools),
                Some(app) => (app / columns, app % columns),
            };
            let (x, y) = (column as f32 * pitch, row as f32 * pitch);
            Rect::new(left + gap / 2.0 + x, first + y, icon, icon)
        }));
    }
    Plan {
        plate,
        row,
        board,
        icons,
        lines,
        pitch,
        columns,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Size = Size {
        width: 1200.0,
        height: 800.0,
    };

    fn counts(kept: usize, open: usize) -> Counts {
        let tools = 2;
        Counts { tools, kept, open }
    }

    fn at(counts: Counts, expanded: bool) -> Plan {
        plan(&DockStyle::default(), SCREEN, 28.0, counts, expanded)
    }

    fn overlap(a: Rect, b: Rect) -> bool {
        a.x < b.right() - 0.01
            && b.x < a.right() - 0.01
            && a.y < b.bottom() - 0.01
            && b.y < a.bottom() - 0.01
    }

    #[test]
    fn closed_it_is_one_row_that_fits_however_much_is_in_it() {
        for kept in [0, 1, 6, 12, 40, 90] {
            let p = at(counts(kept, 3), false);
            let y = p.icons[0].y;
            assert!(p.icons.iter().all(|i| i.y == y), "{kept}: one row");
            assert!(p.plate.x >= SIDE - 1.0 && p.plate.right() <= 1200.0 - SIDE + 1.0);
            assert!(p.plate.height <= 58.5, "{kept}: {:?}", p.plate);
            assert_eq!((p.plate, p.board.height), (p.row, 0.0));
            assert_eq!(p.plate.bottom(), 794.0);
        }
        let few = at(counts(3, 0), false);
        assert_eq!(few.icons[0].width, 44.0);
        assert_eq!(
            (few.lines.len(), at(counts(3, 1), false).lines.len()),
            (1, 2)
        );
        assert_eq!(at(counts(0, 0), false).lines.len(), 0);
    }

    #[test]
    fn the_board_is_as_large_whatever_is_in_the_row() {
        let boards = [0, 3, 6, 12, 30, 40].map(|kept| {
            let p = at(counts(kept, 1), true);
            assert_eq!(p.columns, 8);
            assert!(p.plate.y >= 28.0);
            assert!((p.board.bottom() - p.row.y).abs() < 0.01, "it stands on it");
            (p.board.x, p.board.width, p.board.height)
        });
        assert!(boards.iter().all(|b| *b == boards[0]), "{boards:?}");
        assert!((boards[0].2 - (6.0 * 51.0 + 7.0)).abs() < 0.01);
    }

    #[test]
    fn what_does_not_fit_wraps_on_the_columns_and_the_tools_stay_first() {
        // Two tools and ten apps, eight in the first row.
        let p = at(counts(9, 1), true);
        assert!(p.lines.is_empty());
        let (tools, apps) = p.icons.split_at(2);
        assert!(apps[..8].iter().all(|a| a.y == apps[0].y));
        assert!(tools.iter().chain(&apps[8..]).all(|i| i.y > apps[0].y));
        assert_eq!(tools[0].x, apps[0].x, "below the first column");
        assert!(tools[0].x < tools[1].x && tools[1].x < apps[8].x);
        // The tools have a row of their own rather than sit on an app.
        for kept in 0..60 {
            let p = at(counts(kept, 1), true);
            for (i, a) in p.icons.iter().enumerate() {
                assert!(p.icons[i + 1..].iter().all(|b| !overlap(*a, *b)), "{kept}");
                assert!(a.y >= p.row.y && a.bottom() <= p.row.bottom());
                assert!(a.x >= p.plate.x && a.right() <= p.plate.right());
            }
        }
    }

    #[test]
    fn a_short_row_stays_where_it_is() {
        let (closed, open) = (at(counts(4, 1), false), at(counts(4, 1), true));
        assert_eq!((closed.icons, closed.lines), (open.icons, open.lines));
    }

    #[test]
    fn a_small_screen_has_a_smaller_board() {
        let screen = Size::new(300.0, 260.0);
        let p = plan(&DockStyle::default(), screen, 28.0, counts(9, 0), true);
        assert!(p.columns < 8 && p.plate.x >= 0.0 && p.plate.right() <= 300.0);
        assert!(p.board.height >= 51.0);
        let none = plan(
            &DockStyle::default(),
            Size::new(1.0, 1.0),
            28.0,
            counts(9, 0),
            true,
        );
        assert!(none.icons.iter().all(|i| i.x.is_finite() && i.width > 0.0));
    }
}
