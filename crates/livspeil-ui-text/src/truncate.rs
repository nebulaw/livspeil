// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! Single-line truncation with a trailing ellipsis.

use unicode_segmentation::UnicodeSegmentation;

/// The ellipsis appended to truncated text.
pub const ELLIPSIS: &str = "\u{2026}";

/// The text to draw for `text` in at most `width`, cut with an ellipsis,
/// or `None` when `measure(text)` already fits (half a pixel of slack).
///
/// The cut is the longest start of `text` that ends on a grapheme
/// boundary (so combining marks, emoji sequences and Indic clusters are
/// never split) and still fits once trailing spaces are dropped and the
/// ellipsis is added. When not even the ellipsis fits, the result is the
/// ellipsis alone (the box clips it); a width of zero or less gives an
/// empty string.
///
/// The cut is logical: the end of the string goes. For a single-direction
/// paragraph, right-to-left included, that is the visual end, and the
/// ellipsis is shaped with the paragraph's direction so it lands on the
/// visual end too (the left in Arabic or Hebrew). In mixed-direction text
/// the logical end can sit inside the line visually.
pub fn truncate_end(
    text: &str,
    width: f32,
    mut measure: impl FnMut(&str) -> f32,
) -> Option<String> {
    if measure(text) <= width + 0.5 {
        return None;
    }
    if width <= 0.0 {
        return Some(String::new());
    }
    let ends: Vec<usize> = text
        .grapheme_indices(true)
        .map(|(i, g)| i + g.len())
        .collect();
    let candidate = |end: usize| {
        let mut s = text[..end].trim_end().to_owned();
        s.push_str(ELLIPSIS);
        s
    };
    // Widths grow with the cut (up to shaping noise), so search for the
    // last end that fits.
    let (mut lo, mut hi) = (0usize, ends.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        if measure(&candidate(ends[mid])) <= width + 0.5 {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    Some(match lo {
        0 => ELLIPSIS.to_owned(),
        n => candidate(ends[n - 1]),
    })
}
