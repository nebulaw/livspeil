// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The stage on the interface's layers: the one place that writes where a
//! window is seen, how opaque it is and whether it takes input. What is drawn
//! and what the pointer meets both follow the layers, so they never differ.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use livspeil_desk::{Rect, Size, SurfaceId, WorkspaceId};
use livspeil_ui_compositor::NodeId;
use livspeil_ui_core::{App, Layer, Render, View};
use livspeil_ui_layout::{Transform2D, Vec2};

use super::changes::Desk;
use super::fit::{ContentBox, Fit, Sizing};
use super::{Seen, Stage};
use crate::motion::{Bump, Switch};

/// The stage every window frame and the desktop's keys share.
pub(crate) type SharedShow = Rc<RefCell<Show>>;

/// A window's layer and where its element is laid out.
#[derive(Clone, Copy, Debug)]
struct Laid {
    id: SurfaceId,
    layer: Layer,
    rect: Rect,
    /// How its app's picture fits it, if it shows one.
    fit: Option<Fit>,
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
    /// The switch and the bump still move by themselves (S6 ends that), and
    /// these windows stay where they are seen while their new workspace
    /// slides in under them.
    pub(crate) switch: Option<Switch>,
    pub(crate) bump: Option<Bump>,
    carried: BTreeSet<NodeId>,
}

impl Show {
    /// Bring the stage up to date with the desktop. The windows it brings to
    /// their places are shown there with [`Self::lay`].
    pub(crate) fn follow(&mut self, app: &mut App, desk: &Desk) {
        self.stage.set_motion(app.motion());
        self.stage.keep_spaces_still();
        self.stage.follow(desk);
        self.show_moved(app);
    }

    /// The element of window `id` is laid out at `rect` now, on `layer`.
    pub(crate) fn lay(&mut self, app: &mut App, id: SurfaceId, layer: Layer, rect: Rect) {
        if let Some(node) = self.stage.node(id) {
            let laid = Laid {
                id,
                layer,
                rect,
                fit: self.laid.get(&node).and_then(|l| l.fit),
            };
            self.laid.insert(node, laid);
            self.show(app, node);
        }
    }

    /// Window `id` shows an app's picture in `content`, or what is laid out at
    /// any size (`None`).
    pub(crate) fn fit(&mut self, app: &mut App, id: SurfaceId, content: Option<ContentBox>) {
        let Some(node) = self.stage.node(id) else {
            return;
        };
        let Some(laid) = self.laid.get_mut(&node) else {
            return;
        };
        match (&mut laid.fit, content) {
            (Some(fit), Some(content)) => fit.set(content),
            (fit, Some(content)) => *fit = Some(Fit::new(content)),
            (fit, None) => {
                if let Some(before) = fit.take() {
                    before.layer().set_frame(app, None);
                    before.layer().set_transform(app, Transform2D::IDENTITY);
                }
            }
        }
        self.show(app, node);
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

    /// `windows` stay where they are seen while the switch that starts now
    /// brings their workspace in.
    pub(crate) fn carry(&mut self, app: &mut App, windows: &[SurfaceId]) {
        let nodes = windows.iter().filter_map(|id| self.stage.node(*id));
        let before = std::mem::replace(&mut self.carried, nodes.collect());
        for node in before.union(&self.carried.clone()) {
            self.show(app, *node);
        }
    }

    /// The pointer takes window `id` where it is seen; a tile (`dim`) lets
    /// the one it would trade places with show through.
    pub(crate) fn hold(&mut self, app: &mut App, id: SurfaceId, dim: bool) {
        self.taken = self.stage.hold(id, dim).map(|seen| (id, seen));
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
        let late = self.late().next().is_some();
        self.stage.is_moving() || self.switch.is_some() || self.bump.is_some() || late
    }

    /// Move everything on by `dt` seconds. Returns whether the view has to
    /// draw the desktop again: a window arrived in another workspace, or a
    /// closed one is gone.
    fn step(&mut self, app: &mut App, dt: f32) -> bool {
        // A time that is no time moves nothing.
        self.now += Duration::try_from_secs_f32(dt).unwrap_or_default();
        self.stage.tick(self.now);
        self.step_spaces(app, dt);
        let arrived = self.stage.take_arrived();
        self.show_moved(app);
        for node in self.late().collect::<Vec<_>>() {
            self.show(app, node);
        }
        arrived || !self.gone.is_empty()
    }

    fn step_spaces(&mut self, app: &mut App, dt: f32) {
        if let Some(mut s) = self.switch.take() {
            if s.step(dt) {
                s.show(app);
                self.switch = Some(s);
            } else {
                s.finish(app);
            }
            let carried = self.carried.clone();
            for node in &carried {
                self.show(app, *node);
            }
            if self.switch.is_none() {
                self.carried.clear();
            }
        }
        if let Some(mut b) = self.bump.take() {
            if b.step(dt) {
                b.show(app);
                self.bump = Some(b);
            } else {
                b.finish(app);
            }
        }
    }

    fn show_moved(&mut self, app: &mut App) {
        for node in self.stage.take_moved() {
            self.show(app, node);
        }
    }

    /// Set the layer of `node` to how the stage has it now.
    fn show(&mut self, app: &mut App, node: NodeId) {
        let Some(laid) = self.laid.get(&node).copied() else {
            return;
        };
        let Some(mut seen) = self.stage.seen(node) else {
            self.laid.remove(&node);
            self.gone.push(laid.id);
            laid.layer.set_opacity(app, 0.0);
            return;
        };
        if self.carried.contains(&node) {
            seen.frame.x -= self.switch.as_ref().map_or(0.0, Switch::offset);
        }
        let (frame, transform) = place(app, laid.rect, &seen);
        laid.layer.set_frame(app, frame);
        laid.layer.set_transform(app, transform);
        laid.layer.set_opacity(app, seen.opacity);
        laid.layer.set_inert(app, seen.inert);
        self.show_content(app, node, frame, seen.resizing);
    }

    /// Set the layer of what the app of `node` shows: its window is seen at
    /// `frame`, if that is another size than its place.
    fn show_content(
        &mut self,
        app: &mut App,
        node: NodeId,
        frame: Option<livspeil_ui_layout::Rect>,
        resizing: bool,
    ) {
        let Some(laid) = self.laid.get_mut(&node) else {
            return;
        };
        let Some(fit) = &mut laid.fit else {
            return;
        };
        let id = laid.id;
        // Sent away, or held while its place changes, it keeps its size, and its
        // app is asked for another.
        let elsewhere = || self.stage.is_leaving(id) || self.stage.is_held(id);
        let sizing = if self.stage.is_sized(id) {
            Sizing::Hand
        } else if resizing || (frame.is_some() && elsewhere()) {
            Sizing::Desktop
        } else {
            Sizing::Rest
        };
        let window = frame.map_or(Size::new(laid.rect.width, laid.rect.height), |f| {
            Size::new(app.snap_to_pixels(f.width), app.snap_to_pixels(f.height))
        });
        let (frame, transform) = match fit.at(self.now, window, sizing) {
            Some((frame, transform)) => (Some(frame), transform),
            None => (None, Transform2D::IDENTITY),
        };
        fit.layer().set_frame(app, frame);
        fit.layer().set_transform(app, transform);
    }

    /// The windows whose app is late for a size they have arrived at.
    fn late(&self) -> impl Iterator<Item = NodeId> {
        let late = |laid: &Laid| laid.fit.is_some_and(|fit| fit.is_late());
        self.laid
            .iter()
            .filter(move |(_, laid)| late(laid))
            .map(|(node, _)| *node)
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
