// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Dragging an app within the dock, into it from the board, and out of it.

use livspeil_ui_core::{Animated, App, DragEvent, DragPhase, EventCx, View};
use livspeil_ui_layout::{Point, Rect};

use super::{DockView, Key, Moving, Placed, follow, go_out_or_in, settle};

/// An app that the pointer has.
#[derive(Clone, Debug)]
pub(super) struct Drag {
    /// Its desktop file id.
    pub(super) id: String,
    /// Where the pointer is.
    pub(super) at: Point,
    /// The room that is made for it: before which of the kept apps.
    pub(super) hole: Option<usize>,
    /// It is kept, and let go elsewhere it is not any more.
    pub(super) kept: bool,
}

/// How far from the row, in icons, it still has room for the app.
const NEAR: f32 = 0.6;

/// The app `id`, of the row (`in_row`) or of the board, is dragged.
pub(super) fn dragged(
    view: View<DockView>,
    cx: &mut EventCx<'_>,
    id: &str,
    event: &DragEvent,
    in_row: bool,
) {
    let at = cx.layout_position(event.position);
    let has_it = view.read(cx).drag.as_ref().is_some_and(|d| d.id == id);
    match event.phase {
        DragPhase::Start => {
            view.update(cx, |v, _| {
                let kept = in_row && v.kept.ids().iter().any(|k| k == id);
                v.drag = Some(Drag {
                    id: id.to_owned(),
                    at,
                    hole: None,
                    kept,
                });
            });
            go_out_or_in(view, cx);
            carry(view, cx, at);
        }
        DragPhase::Move if has_it => carry(view, cx, at),
        DragPhase::End if has_it => {
            carry(view, cx, at);
            let_go(view, cx, true);
        }
        DragPhase::Cancel if has_it => let_go(view, cx, false),
        _ => {}
    }
}

/// The pointer has the app at `at`.
fn carry(view: View<DockView>, app: &mut App, at: Point) {
    let hole = {
        let v = view.read(app);
        nearest_hole(v, app, at)
    };
    let icon = app.theme().tokens.components.dock.icon_size;
    let new = view.update(app, |v, cx| {
        let Some(drag) = &mut v.drag else {
            return false;
        };
        let new = drag.hole != hole;
        (drag.at, drag.hole) = (at, hole);
        let key = Key::App(drag.id.clone());
        let under = Rect::new(at.x - icon / 2.0, at.y - icon / 2.0, icon, icon);
        let placed = v.placed.entry(key).or_insert_with(|| Placed {
            at: Moving::new(under),
            seen: Animated::new(1.0),
        });
        placed.at.set(under);
        placed.seen.set(1.0);
        cx.notify();
        new
    });
    if new {
        settle(view, app, false);
    }
}

/// Of all the places the row could make room at, the one nearest the pointer;
/// none when it is not at the row.
fn nearest_hole(v: &DockView, app: &App, at: Point) -> Option<usize> {
    let icon = app.theme().tokens.components.dock.icon_size;
    let row = v.plan.row;
    let near = at.x >= row.x - icon * NEAR
        && at.x <= row.right() + icon * NEAR
        && at.y >= row.y - icon * NEAR;
    if !near {
        return None;
    }
    let mut counts = v.counts();
    if v.drag.as_ref().is_some_and(|d| d.hole.is_none()) {
        counts.kept += 1;
    }
    // Where the kept apps are does not depend on which of them is the hole.
    let plan = v.plan_for(app, counts, v.is_expanded(app));
    let far = |r: &Rect| {
        let c = r.center();
        (c.x - at.x).hypot(c.y - at.y)
    };
    let kept = plan.icons.iter().skip(counts.tools).take(counts.kept);
    let holes = kept.enumerate();
    let nearest = holes.min_by(|(_, a), (_, b)| far(a).total_cmp(&far(b)));
    nearest.map(|(i, _)| i)
}

/// The pointer lets the app go; if it is not `done`, everything is as before.
fn let_go(view: View<DockView>, app: &mut App, done: bool) {
    view.update(app, |v, cx| {
        let Some(drag) = v.drag.take() else {
            return;
        };
        cx.notify();
        if !done {
            return;
        }
        match drag.hole {
            Some(at) => {
                let others = v.cells.iter().filter(|c| c.kept);
                let mut others = others
                    .filter_map(|c| c.key.app())
                    .filter(|id| *id != drag.id);
                let next = others.nth(at).map(str::to_owned);
                v.kept.put(&drag.id, next.as_deref());
            }
            None if drag.kept => v.kept.remove(&drag.id),
            None => {}
        }
    });
    follow(view, app);
    // Also when nothing else is different: it goes back to its place.
    settle(view, app, false);
    go_out_or_in(view, app);
}
