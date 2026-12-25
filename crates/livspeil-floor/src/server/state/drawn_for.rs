// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which size a window's content was drawn for (D117: Live learns from it how
//! long an app takes to draw for a size it is asked for). A client acknowledges a
//! size, and the next buffer it commits is for it; the buffer it has may wait
//! for its GPU while it acknowledges the next one, and a commit without a
//! buffer draws nothing. So the size is part of the commit that attaches the
//! buffer, and applies with it.

use super::*;
use smithay::wayland::compositor::{Cacheable, SurfaceData};
use smithay::wayland::shell::xdg::{self, SurfaceCachedState, XdgToplevelSurfaceData};

/// The size acknowledged as a surface's buffer was committed, double-buffered
/// with that commit; `None` while the client chose the size.
#[derive(Clone, Copy, Debug, Default)]
struct DrawnFor(Option<Answer>);

/// A commit with a buffer, and the size acknowledged by then.
#[derive(Clone, Copy, Debug)]
struct Answer(Option<(u32, u32)>);

impl Cacheable for DrawnFor {
    fn commit(&mut self, _dh: &DisplayHandle) -> Self {
        DrawnFor(self.0.take())
    }

    fn merge_into(self, into: &mut Self, _dh: &DisplayHandle) {
        // A commit without a buffer leaves the content, and so its size.
        if self.0.is_some() {
            *into = self;
        }
    }
}

/// A window's content as Live was told of it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Drawn {
    /// The size it has.
    size: (u32, u32),
    /// The size it was drawn for.
    answers: (u32, u32),
}

/// A buffer is about to be committed to the surface of `states`.
pub(super) fn note_buffer(states: &SurfaceData) {
    let Some(toplevel) = states.data_map.get::<XdgToplevelSurfaceData>() else {
        return;
    };
    let acked = toplevel
        .lock()
        .ok()
        .and_then(|data| size_asked(data.last_acked.as_ref()?));
    let mut drawn_for = states.cached_state.get::<DrawnFor>();
    drawn_for.pending().0 = Some(Answer(acked));
}

impl ServerState {
    /// The size that the content of window `index`'s root `surface`, `size`
    /// large, was drawn for ([`SurfaceFrame::answers`]).
    ///
    /// An app that draws on another thread may acknowledge a size and still
    /// commit the picture it had begun. That has a size the app acknowledged
    /// before, or the one of its last picture (some draw in whole rows and
    /// columns), though the app's limits allow the new one.
    pub(super) fn answers(
        &mut self,
        index: usize,
        surface: &WlSurface,
        size: (u32, u32),
    ) -> Option<(u32, u32)> {
        let (asked, allowed) = with_states(surface, |states| {
            let mut drawn_for = states.cached_state.get::<DrawnFor>();
            let asked = drawn_for.current().0.and_then(|answer| answer.0);
            (asked, asked.is_some_and(|size| allows(states, size)))
        });
        let window = &mut self.windows[index];
        let begun = || {
            if window.acked_sizes.contains(&size) {
                return Some(size);
            }
            let last = window.drawn.filter(|last| last.size == size);
            last.map(|last| last.answers)
        };
        let answers = if allowed && asked != Some(size) {
            begun().or(asked)
        } else {
            asked
        };
        window.drawn = Some(Drawn {
            size,
            answers: answers.unwrap_or(size),
        });
        answers
    }
}

/// The last sizes a client acknowledged: few enough to know what a picture it
/// has begun can be for.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct AckedSizes([Option<(u32, u32)>; 4]);

impl AckedSizes {
    pub(super) fn push(&mut self, size: Option<(u32, u32)>) {
        if size.is_some() && self.0[0] != size {
            self.0.rotate_right(1);
            self.0[0] = size;
        }
    }

    fn contains(&self, size: &(u32, u32)) -> bool {
        self.0.contains(&Some(*size))
    }
}

/// The size `state` asks for; `None` when it leaves it to the client.
pub(super) fn size_asked(state: &xdg::ToplevelState) -> Option<(u32, u32)> {
    let size = state.size?;
    let side = |v| u32::try_from(v).ok().filter(|v| *v > 0);
    Some((side(size.w)?, side(size.h)?))
}

/// Whether the limits the window of `states` has declared allow `size`.
fn allows(states: &SurfaceData, size: (u32, u32)) -> bool {
    let mut limits = states.cached_state.get::<SurfaceCachedState>();
    let limits = limits.current();
    let (least, most) = (limits.min_size, limits.max_size);
    let within = |side: u32, least: i32, most: i32| {
        let side = i32::try_from(side).unwrap_or(i32::MAX);
        side >= least && (most == 0 || side <= most)
    };
    within(size.0, least.w, most.w) && within(size.1, least.h, most.h)
}
