// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stage on the interface's layers: the one place that writes where a
//! window or a workspace is seen, how opaque it is and whether it takes input,
//! and that says what size an app is to draw for. What is drawn
//! and what the pointer meets both follow the layers, so they never differ.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use livspeil_desk::{Rect, Size, SurfaceId, WorkspaceId};
use livspeil_ui_compositor::NodeId;
use livspeil_ui_core::{App, Layer, Render, View};
use livspeil_ui_layout::{Transform2D, Vec2};

use super::changes::Desk;
use super::{Seen, Stage};

/// The stage every window frame and the desktop's keys share.
pub(crate) type SharedShow = Rc<RefCell<Show>>;

/// A window's layer and where its element is laid out.
#[derive(Debug)]
struct Laid {
    id: SurfaceId,
    layer: Layer,
    rect: Rect,
    /// The workspace whose group its element is in.
    space: Option<WorkspaceId>,
    /// The size its app was asked to draw for last.
    said: Option<Size>,
}

/// How the stage says what size a window's app is to draw for: the window,
/// the size of its whole rect, and whether the pointer has it at that size.
type Tell = Rc<dyn Fn(&mut App, SurfaceId, Size, bool)>;

/// Who hears it, if anyone does.
#[derive(Clone, Default)]
struct Teller(Option<Tell>);

impl fmt::Debug for Teller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Teller({})", self.0.is_some())
    }
}

#[derive(Debug, Default)]
pub(crate) struct Show {
    stage: Stage,
    /// The stage's clock: the sum of the frames' times.
    now: Duration,
    laid: BTreeMap<NodeId, Laid>,
    /// The window the pointer took, and where it was seen then.
    taken: Option<(SurfaceId, Rect)>,
    /// Closed windows that are gone since the view last looked.
    gone: Vec<SurfaceId>,
    /// The layer of each workspace's group.
    spaces: BTreeMap<WorkspaceId, Layer>,
    teller: Teller,
}

impl Show {
    /// A stage that says with `tell` what size each window's app is to draw
    /// for (D119).
    pub(crate) fn telling(tell: impl Fn(&mut App, SurfaceId, Size, bool) + 'static) -> Self {
        Show {
            teller: Teller(Some(Rc::new(tell))),
            ..Show::default()
        }
    }

    /// Bring the stage up to date with the desktop. The windows it brings to
    /// their places are shown there with [`Self::lay`].
    pub(crate) fn follow(&mut self, app: &mut App, desk: &Desk) {
        self.stage.set_motion(app.motion());
        self.stage.follow(desk);
        self.show_moved(app);
    }

    /// The element of window `id` is laid out at `rect` now, on `layer`.
    pub(crate) fn lay(&mut self, app: &mut App, id: SurfaceId, layer: Layer, rect: Rect) {
        if let Some(node) = self.stage.node(id) {
            let laid = self.laid.entry(node).or_insert_with(|| Laid {
                id,
                layer,
                rect,
                space: None,
                said: None,
            });
            (laid.layer, laid.rect) = (layer, rect);
            self.show(app, node);
        }
    }

    /// The workspace window `id` is drawn in: the one it is on, or the one
    /// it is still leaving.
    pub(crate) fn space(&self, id: SurfaceId) -> Option<WorkspaceId> {
        self.stage.space(id)
    }

    /// Whether window `id` is on its way to another workspace.
    pub(crate) fn is_leaving(&self, id: SurfaceId) -> bool {
        self.stage.is_leaving(id)
    }

    /// Whether the closed window `id`, laid out before, is still seen.
    pub(crate) fn is_closing(&self, id: SurfaceId) -> bool {
        self.stage.node(id).is_none() && self.laid.values().any(|l| l.id == id)
    }

    /// The closed windows that are gone since the last call.
    pub(crate) fn take_gone(&mut self) -> Vec<SurfaceId> {
        std::mem::take(&mut self.gone)
    }

    /// The group of workspace `id` is on `layer`.
    pub(crate) fn lay_space(&mut self, app: &mut App, id: WorkspaceId, layer: Layer) {
        if self.spaces.insert(id, layer) != Some(layer) {
            self.show_spaces(app);
        }
    }

    /// The shown workspace goes a little `toward` (a unit vector) and comes
    /// back, further if nothing else would show it (`far`): a key asked for
    /// what cannot be done.
    pub(crate) fn nudge(&mut self, app: &mut App, toward: Vec2, far: bool) {
        self.stage.set_motion(app.motion());
        self.stage.nudge(toward, far);
        self.show_moved(app);
    }

    /// The pointer takes window `id` where it is seen; a tile (`dim`) lets
    /// the one it would trade places with show through.
    pub(crate) fn hold(&mut self, app: &mut App, id: SurfaceId, dim: bool) {
        self.taken = self.stage.hold(id, dim).map(|seen| (id, seen));
        self.show_moved(app);
    }

    /// Whether window `id` is seen moving: a press has to catch it, before it
    /// is gone from under the pointer.
    pub(crate) fn is_window_moving(&self, id: SurfaceId) -> bool {
        self.stage.is_window_moving(id)
    }

    /// Whether workspaces are still on their way.
    pub(crate) fn is_sliding(&self) -> bool {
        self.stage.is_sliding()
    }

    /// The pointer takes an edge of window `id`, where it is seen.
    pub(crate) fn hold_edge(&mut self, app: &mut App, id: SurfaceId) {
        self.taken = self.stage.hold_edge(id).map(|seen| (id, seen));
        self.show_moved(app);
    }

    /// Where the pointer took window `id`, while it holds it.
    pub(crate) fn taken_at(&self, id: SurfaceId) -> Option<Rect> {
        self.taken
            .filter(|(taken, _)| *taken == id && self.stage.is_held(id))
            .map(|(_, at)| at)
    }

    /// The pointer resizes window `id` to `rect`, or a tile that makes room.
    pub(crate) fn size(&mut self, app: &mut App, id: SurfaceId, rect: Rect) {
        self.stage.size(id, rect);
        self.show_moved(app);
    }

    /// The pointer has window `id` at `rect`.
    pub(crate) fn drag(&mut self, app: &mut App, id: SurfaceId, rect: Rect) {
        self.stage.drag(id, rect);
        self.show_moved(app);
    }

    /// The pointer lets window `id` go, thrown at `velocity` (pixels per
    /// second) or, without one, only put down. Call it after the command that places the window: it moves from where
    /// it is seen to `rect`, or without one to where it was before.
    pub(crate) fn let_go(
        &mut self,
        app: &mut App,
        id: SurfaceId,
        rect: Option<Rect>,
        velocity: Option<Vec2>,
    ) {
        self.stage.let_go(id, rect, velocity);
        self.show_moved(app);
    }

    /// Let every window go that is held (a resize ends), to where `placed`
    /// has it, or to where it was before.
    pub(crate) fn let_all_go(&mut self, app: &mut App, placed: impl Fn(SurfaceId) -> Option<Rect>) {
        for id in self.stage.held() {
            self.stage.let_go(id, placed(id), None);
        }
        self.show_moved(app);
    }

    /// Whether anything still moves.
    pub(crate) fn is_moving(&self) -> bool {
        self.stage.is_moving()
    }

    /// Move everything on by `dt` seconds. Returns whether the view has to
    /// draw the desktop again: a window arrived in another workspace, or a
    /// closed one is gone.
    fn step(&mut self, app: &mut App, dt: f32) -> bool {
        // A time that is no time moves nothing.
        self.now += Duration::try_from_secs_f32(dt).unwrap_or_default();
        self.stage.tick(self.now);
        let arrived = self.stage.take_arrived();
        self.show_moved(app);
        arrived || !self.gone.is_empty()
    }

    fn show_moved(&mut self, app: &mut App) {
        let mut moved = self.stage.take_moved();
        if moved.iter().any(|node| !self.laid.contains_key(node)) {
            self.show_spaces(app);
            // Their elements are in groups that may have moved.
            let still = self.laid.keys().filter(|node| self.stage.is_still(**node));
            moved.extend(still);
        }
        for node in moved {
            self.show(app, node);
        }
    }

    /// Where the layer of the group of workspace `id` is, in whole device
    /// pixels, and how opaque. One that is not seen is in its place.
    fn group_at(&self, app: &App, id: WorkspaceId) -> Option<(Vec2, f32)> {
        let (by, opacity) = self.stage.seen_space(id)?;
        let at = if opacity > 0.0 {
            Vec2::new(app.snap_to_pixels(by.x), app.snap_to_pixels(by.y))
        } else {
            Vec2::ZERO
        };
        Some((at, opacity))
    }

    /// Set the layers of the workspaces' groups. There are 32 at most.
    fn show_spaces(&mut self, app: &mut App) {
        let mut spaces = std::mem::take(&mut self.spaces);
        spaces.retain(|id, layer| {
            let Some((by, opacity)) = self.group_at(app, *id) else {
                return false;
            };
            layer.set_transform(app, Transform2D::translate(by));
            layer.set_opacity(app, opacity);
            true
        });
        self.spaces = spaces;
    }

    /// Set the layer of `node` to how the stage has it now, and say what size
    /// its app is to draw for.
    fn show(&mut self, app: &mut App, node: NodeId) {
        let Some(laid) = self.laid.get_mut(&node) else {
            return;
        };
        let (id, layer, rect) = (laid.id, laid.layer, laid.rect);
        // A closed one stays in the group it was in.
        laid.space = self.stage.space(id).or(laid.space);
        let space = laid.space;
        let Some(mut seen) = self.stage.seen(node) else {
            self.laid.remove(&node);
            self.gone.push(id);
            layer.set_opacity(app, 0.0);
            return;
        };
        self.tell(app, node, &seen);
        if self.stage.is_still(node)
            && let Some((by, _)) = space.and_then(|space| self.group_at(app, space))
        {
            // Its element is in the group, which moves; the window does not.
            (seen.frame.x, seen.frame.y) = (seen.frame.x - by.x, seen.frame.y - by.y);
        }
        let (frame, transform) = place(app, rect, &seen);
        layer.set_frame(app, frame);
        layer.set_transform(app, transform);
        layer.set_opacity(app, seen.opacity);
        layer.set_inert(app, seen.inert);
    }

    /// Say what size the app of `node` is to draw for ([`Stage::ask`]).
    fn tell(&mut self, app: &mut App, node: NodeId, seen: &Seen) {
        let (Some(tell), Some(laid)) = (self.teller.0.clone(), self.laid.get_mut(&node)) else {
            return;
        };
        let ask = self.stage.ask(laid.id, seen, laid.said);
        laid.said = Some(ask.size);
        tell(app, laid.id, ask.size, ask.by_hand);
    }
}

/// The frame and the transform that show an element laid out at `laid` as
/// `seen`. A window of the size it is laid out at is only moved, by whole
/// device pixels, and nothing is laid out; one of another size is laid out at
/// that size, so its title bar and buttons keep theirs. The zoom of a window
/// that opens or closes scales all of it about its centre.
fn place(app: &App, laid: Rect, seen: &Seen) -> (Option<livspeil_ui_layout::Rect>, Transform2D) {
    let r = seen.frame;
    let resized = r.width != laid.width || r.height != laid.height;
    let frame = resized.then(|| livspeil_ui_layout::Rect::new(r.x, r.y, r.width, r.height));
    let snap = |to: f32, from: f32| app.snap_to_pixels(to) - app.snap_to_pixels(from);
    let mut by = if resized {
        Vec2::ZERO
    } else {
        Vec2::new(snap(r.x, laid.x), snap(r.y, laid.y))
    };
    let scale = seen.scale;
    if scale == Vec2::new(1.0, 1.0) {
        return (frame, Transform2D::translate(by));
    }
    by.x += r.width * (1.0 - scale.x) / 2.0;
    by.y += r.height * (1.0 - scale.y) / 2.0;
    let zoom = Transform2D::scale(scale.x, scale.y);
    (frame, zoom.then(Transform2D::translate(by)))
}

/// Keep the stage moving until it rests; `view` is drawn again when what it
/// draws has changed.
pub(crate) fn drive<V: Render>(app: &mut App, view: View<V>, show: &SharedShow) {
    if app.is_animating(view.id(), "motion") {
        return;
    }
    let show = show.clone();
    app.animate(view.id(), "motion", move |app, dt| {
        let changed = show.borrow_mut().step(app, dt);
        if changed {
            view.update(app, |_, cx| cx.notify());
        }
        show.borrow().is_moving()
    });
}
