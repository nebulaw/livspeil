// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the desktop does, as changes to the scene: the rules of
//! `specs/desk.md`, "How motion behaves". Nothing here changes the scene or
//! knows a clock or the interface: with the scene as it is seen, the same
//! calls always give the same changes.
//!
//! A [`Book`] remembers what it has told the scene: the node of each window
//! and workspace, and what is to happen when a motion ends. Places are the
//! desktop's; where something is seen is the scene's to know.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use livspeil_desk::{Desktop, Rect, Surface, SurfaceId, WorkspaceId};
use livspeil_ui_compositor::{
    Change, Content, ContentId, Event, How, NodeFlags, NodeId, Prop, PropKind, ROOT, Tag, Tree,
    Velocity,
};
use livspeil_ui_layout::Vec2;
use livspeil_ui_theme::{
    ChangeKind, Interrupt, Motion, MotionConfig, MotionSpec, PropertyKind, Rest, Style,
};

use super::strip::Strip;

/// How small a window is when it starts to open or ends closing.
const SHRUNK: f32 = 0.92;
/// How far a window sent to another workspace slides toward it, and one that
/// is minimized toward the dock.
const SENT: f32 = 48.0;
/// How far the workspace goes toward where a key could not take the window.
const NUDGE: f32 = 8.0;
/// How many times as far for a window that fills the screen: it has no gaps
/// around it that show the way.
const FAR: f32 = 3.0;
/// How much of a tile shows through while the pointer holds it.
const HELD_TILE: f32 = 0.1;

/// What the desktop shows: its workspaces in order, with their windows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Desk {
    pub(crate) spaces: Vec<Space>,
    /// Which of them is shown.
    pub(crate) shown: usize,
    /// How wide a workspace is.
    pub(crate) width: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Space {
    pub(crate) id: WorkspaceId,
    pub(crate) windows: Vec<(SurfaceId, Rect)>,
    /// The windows on it that are minimized, and where they are when they are
    /// shown again.
    pub(crate) minimized: Vec<(SurfaceId, Rect)>,
}

impl Desk {
    pub(crate) fn of(desktop: &Desktop, width: f32) -> Self {
        let windows = |i| {
            let stack = desktop.stack_on(i);
            stack.map(|s: &Surface| (s.id(), s.rect())).collect()
        };
        let minimized = |id| {
            let its = desktop.minimized().filter(move |s| s.workspace() == id);
            its.map(|s| (s.id(), s.rect())).collect()
        };
        let spaces = desktop.workspaces().iter().enumerate();
        Desk {
            spaces: spaces
                .map(|(i, w)| Space {
                    id: w.id(),
                    windows: windows(i),
                    minimized: minimized(w.id()),
                })
                .collect(),
            shown: desktop.shown_workspace(),
            width,
        }
    }
}

/// What moves, as the person's settings have it. A change that cannot move
/// (Reduce Motion, motion off) must not go where it would only pass through:
/// a closing window would jump to its small size and fade there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Moves {
    pub(super) open: bool,
    pub(super) close: bool,
    pub(super) send: bool,
    pub(super) spaces: bool,
    /// A switch lands the one still running first (D106).
    pub(super) lands: bool,
    /// How fast the shown workspace starts to go [`NUDGE`] and come back, in
    /// pixels per second.
    pub(super) nudge: Option<f32>,
    /// How long a workspace that fades away waits for the one that fades in.
    pub(super) covered: Duration,
}

impl Default for Moves {
    fn default() -> Self {
        Self::of(&MotionConfig::default())
    }
}

impl Moves {
    pub(crate) fn of(config: &MotionConfig) -> Self {
        let moves =
            |kind| config.resolve_change(kind, PropertyKind::Movement) != MotionSpec::Instant;
        Moves {
            open: moves(ChangeKind::Open),
            close: moves(ChangeKind::Close),
            send: moves(ChangeKind::Send),
            spaces: moves(ChangeKind::Workspace),
            lands: config.resolve_interrupt(ChangeKind::Workspace) == Interrupt::Finish,
            nudge: nudge(config),
            covered: covered(config),
        }
    }
}

/// When a workspace that fades in covers most of what is behind it. The one
/// that fades away waits for that: two that are half there at once let the
/// black behind them through, and the screen would go dark and light again.
fn covered(config: &MotionConfig) -> Duration {
    const MOST: f32 = 0.8;
    const PARTS: u16 = 256;
    let spec = config.resolve_change(ChangeKind::Workspace, PropertyKind::Appearance);
    let MotionSpec::Run(style) = spec.without_overshoot() else {
        return Duration::ZERO;
    };
    let lasts = lasts(style);
    let motion = Motion {
        from: [0.0],
        velocity: [0.0],
        style,
    };
    let time = |part: u16| lasts * f32::from(part) / f32::from(PARTS);
    let there = |part: &u16| motion.sample([1.0], time(*part), Rest::of(0.004)).value[0] >= MOST;
    let part = (0..=PARTS).find(there).unwrap_or(PARTS);
    Duration::try_from_secs_f32(time(part)).unwrap_or_default()
}

/// How long a motion in `style` lasts, or most of one with a spring.
fn lasts(style: Style) -> f32 {
    match style {
        Style::Curve { duration, .. } => duration,
        Style::Spring(spring) => spring.response,
    }
}

/// The speed at which a motion to where something already is goes [`NUDGE`]
/// pixels out before it turns, in the style nudges have; `None` when they do
/// not move. Read from the motion itself, so it holds for every style: how
/// far one goes is in proportion to the speed it starts with.
fn nudge(config: &MotionConfig) -> Option<f32> {
    const TRIED: f32 = 1000.0;
    const PARTS: u16 = 1024;
    let spec = config.resolve_change(ChangeKind::Nudge, PropertyKind::Movement);
    let MotionSpec::Run(style) = spec.without_overshoot() else {
        return None;
    };
    // It turns well before that is over.
    let lasts = lasts(style);
    let motion = Motion {
        from: [0.0],
        velocity: [TRIED],
        style,
    };
    let at = |part: u16| {
        let time = lasts * f32::from(part) / f32::from(PARTS);
        motion.sample([0.0], time, Rest::of(0.01)).value[0]
    };
    let furthest = (1..=PARTS).map(at).fold(0.0, f32::max);
    (furthest > 0.0).then(|| TRIED * NUDGE / furthest)
}

/// A window's node and where the desktop has the window.
#[derive(Clone, Copy, Debug)]
struct Placed {
    node: NodeId,
    space: WorkspaceId,
    rect: Rect,
    /// Whether the pointer has it: the desktop's place waits until it is let go.
    grip: Grip,
    /// On its way out of the workspace it was sent from, or minimized.
    away: Option<Away>,
    /// It is minimized: once it is gone it is nowhere, until it is shown again.
    minimized: bool,
}

/// What the pointer has of a window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Grip {
    #[default]
    Free,
    /// It moves with the pointer, as large as it was when it was taken.
    Moved,
    /// The pointer has an edge, and has not moved it yet.
    Edge,
    /// The pointer sets its size.
    Sized,
}

/// A window sent to another workspace is seen where it was until it is gone
/// from there; then it waits in its new place.
#[derive(Clone, Copy, Debug)]
struct Away {
    from: WorkspaceId,
    /// Of the motion whose end is its arrival.
    tag: Tag,
}

/// What the scene has been told (see the module docs).
///
/// A window is in its workspace's group, and goes where that goes. One that
/// has to stand still while workspaces slide is not on the strip: it is in the
/// root, where nothing moves it ([`Self::lift`]). That is so for the windows of
/// a workspace that was removed, while the one they go to slides in under
/// them, and for one that the pointer takes meanwhile. When the switch is over
/// the group is where the window is, and the window joins it
/// ([`Self::join`]).
#[derive(Debug, Default)]
pub(crate) struct Book {
    windows: BTreeMap<SurfaceId, Placed>,
    strip: Strip,
    names: Names,
    arrived: bool,
}

/// The ids and tags given out. Neither is used twice.
#[derive(Debug, Default)]
pub(super) struct Names {
    node: u64,
    tag: u64,
}

impl Names {
    pub(super) fn node(&mut self) -> NodeId {
        self.node += 1;
        NodeId(self.node)
    }

    pub(super) fn tag(&mut self) -> Tag {
        self.tag += 1;
        Tag(self.tag)
    }
}

pub(super) fn now(node: NodeId, prop: Prop) -> Change {
    Change::Set {
        node,
        prop,
        how: How::Now,
    }
}

pub(super) fn animate(node: NodeId, prop: Prop, kind: ChangeKind) -> Change {
    tagged(node, prop, kind, Tag::default())
}

pub(super) fn tagged(node: NodeId, prop: Prop, kind: ChangeKind, tag: Tag) -> Change {
    Change::Set {
        node,
        prop,
        how: How::Animate {
            kind,
            velocity: None,
            delay: Duration::ZERO,
            tag,
        },
    }
}

fn frame(r: Rect) -> Prop {
    Prop::Frame(livspeil_ui_layout::Rect::new(r.x, r.y, r.width, r.height))
}

fn flags(node: NodeId, flags: NodeFlags) -> Change {
    Change::Flags { node, flags }
}

/// Whether going from one place to the other is a move or a resize.
fn change_of_place(from: Rect, to: Rect) -> ChangeKind {
    if from.width == to.width && from.height == to.height {
        ChangeKind::Move
    } else {
        ChangeKind::Resize
    }
}

/// Less than this from the size it goes to, a window is there: the last
/// pixel of a way is taken at once, so that the picture drawn for the place
/// fills it from then on.
const LAST: f32 = 1.0;

/// One way of a frame that the clock has `length` long from `start`, and that
/// goes to `to_length` from `to_start`: as it is seen, and whether its length
/// is there. Within the last pixel it has the length it goes to. Of its two
/// edges the one that is nearer to where it goes stays where the clock has
/// it, and the other takes the difference: no edge moves by a pixel for it,
/// and a frame that only moves is as the clock has it.
pub(super) fn last_pixel(
    start: f32,
    length: f32,
    to_start: f32,
    to_length: f32,
) -> (f32, f32, bool) {
    let off = length - to_length;
    if off.abs() >= LAST {
        return (start, length, false);
    }
    let (end, to_end) = (start + length, to_start + to_length);
    let far_is_nearer = (end - to_end).abs() < (start - to_start).abs();
    let start = if far_is_nearer { start + off } else { start };
    (start, to_length, true)
}

/// Where the frame of `node` is seen, before its translation, and whether
/// its size is there: where the clock has it, and within the last pixel of a
/// change of size at the size it goes to ([`last_pixel`]). Everything that
/// asks where a window is seen asks this.
pub(super) fn frame_seen(tree: &Tree, node: NodeId) -> Option<(Rect, bool)> {
    let (Some(Prop::Frame(at)), Some(Prop::Frame(to))) = (
        tree.shown(node, PropKind::Frame),
        tree.model(node, PropKind::Frame),
    ) else {
        return None;
    };
    let (x, wide, there_x) = last_pixel(at.x, at.width, to.x, to.width);
    let (y, high, there_y) = last_pixel(at.y, at.height, to.y, to.height);
    let there = there_x && there_y;
    let frame = if there {
        Rect::new(x, y, wide, high)
    } else {
        Rect::new(at.x, at.y, at.width, at.height)
    };
    Some((frame, there))
}

/// The switch that a change of the desktop brings with it, if any.
#[derive(Clone, Copy)]
struct Turn {
    shown: WorkspaceId,
    /// Another workspace was shown before.
    switched: bool,
    /// It was shown before and is gone now, seen this far from its place; its
    /// windows moved to the one that is shown.
    gone: Option<(WorkspaceId, Vec2)>,
}

impl Placed {
    fn is_held(&self) -> bool {
        self.grip != Grip::Free
    }

    /// Whether it is where the desktop has it, or on its way there: the
    /// pointer can take it.
    fn is_there(&self) -> bool {
        self.away.is_none() && !self.minimized
    }
}

/// Whether the window of `node` stands still, whatever workspaces do.
pub(super) fn is_still(tree: &Tree, node: NodeId) -> bool {
    tree.parent(node) == Some(ROOT)
}

impl Book {
    /// The node of window `id`.
    pub(super) fn node(&self, id: SurfaceId) -> Option<NodeId> {
        self.windows.get(&id).map(|p| p.node)
    }

    /// The workspace window `id` is seen in: until it is gone from there,
    /// the one it was sent from; none for one that is minimized.
    pub(super) fn space(&self, id: SurfaceId) -> Option<WorkspaceId> {
        let p = self.windows.get(&id)?;
        match p.away {
            Some(away) => Some(away.from),
            None => (!p.minimized).then_some(p.space),
        }
    }

    pub(super) fn is_leaving(&self, id: SurfaceId) -> bool {
        self.windows.get(&id).is_some_and(|p| p.away.is_some())
    }

    /// Whether the pointer has window `id`.
    pub(super) fn is_held(&self, id: SurfaceId) -> bool {
        self.windows.get(&id).is_some_and(Placed::is_held)
    }

    /// Whether the pointer sets the size of window `id`.
    pub(super) fn is_sized(&self, id: SurfaceId) -> bool {
        let grip = self.windows.get(&id).map(|p| p.grip);
        grip == Some(Grip::Sized)
    }

    /// The windows the pointer has.
    pub(super) fn held(&self) -> impl Iterator<Item = SurfaceId> {
        self.windows
            .iter()
            .filter(|(_, p)| p.is_held())
            .map(|(id, _)| *id)
    }

    /// Whether a switch still runs.
    #[cfg(test)]
    pub(super) fn is_turning(&self) -> bool {
        self.strip.is_turning()
    }

    /// Whether a window sent away arrived since the last call.
    pub(super) fn take_arrived(&mut self) -> bool {
        std::mem::take(&mut self.arrived)
    }

    /// The changes that bring the scene from what it was last told to `desk`.
    /// `tree` says where things are seen: what leaves does so from there.
    pub(super) fn follow(&mut self, desk: &Desk, moves: Moves, tree: &Tree) -> Vec<Change> {
        let mut out = Vec::new();
        let Some(shown) = desk.spaces.get(desk.shown).map(|s| s.id) else {
            return out;
        };
        let order: Vec<WorkspaceId> = desk.spaces.iter().map(|s| s.id).collect();
        let before = self.strip.shown();
        // How far from its place the workspace that leaves is seen as it does:
        // not at all where the switch before this one lands first.
        let leaves = before.filter(|b| *b != shown).map(|b| {
            let slides = moves.spaces && !moves.lands;
            let by = self.strip.offset(b, tree).filter(|_| slides);
            (b, by.unwrap_or(Vec2::ZERO))
        });
        self.strip.follow(
            &order,
            (desk.shown, desk.width),
            moves,
            tree,
            &mut self.names,
            &mut out,
        );
        let gone = leaves.filter(|(b, _)| !order.contains(b));
        if let Some((_, by)) = leaves.filter(|_| gone.is_none()) {
            // What stood still goes along with its workspace.
            self.join(by, tree, &mut out);
        }
        let turn = Turn {
            shown,
            switched: leaves.is_some(),
            gone,
        };
        let mut there = BTreeSet::new();
        for space in &desk.spaces {
            for &(id, rect) in &space.windows {
                there.insert(id);
                self.window(id, rect, space.id, turn, &order, moves, tree, &mut out);
            }
            for &(id, rect) in &space.minimized {
                there.insert(id);
                self.minimize(id, rect, space.id, turn, moves, tree, &mut out);
            }
        }
        let closed: Vec<SurfaceId> = self
            .windows
            .keys()
            .copied()
            .filter(|id| !there.contains(id))
            .collect();
        for id in closed {
            if let Some(p) = self.windows.remove(&id) {
                close(p, turn, moves, tree, &mut out);
            }
        }
        // Last: nothing that stays is in a group that goes.
        self.leave_groups(&order, &mut out);
        if self.strip.remove_gone(&order, &mut out) {
            self.join(Vec2::ZERO, tree, &mut out);
        }
        self.go_on(&mut out);
        out
    }

    /// Window `id` of `space` is minimized, and has its place at `rect` when it
    /// is shown again. It goes toward the dock and fades, as one that is sent
    /// to another workspace goes toward that.
    #[allow(clippy::too_many_arguments)] // one fact each, used together once
    fn minimize(
        &mut self,
        id: SurfaceId,
        rect: Rect,
        space: WorkspaceId,
        turn: Turn,
        moves: Moves,
        tree: &Tree,
        out: &mut Vec<Change>,
    ) {
        let Some(group) = self.strip.group(space) else {
            return;
        };
        let Some(p) = self.windows.get_mut(&id) else {
            // It was so before anybody looked.
            let node = self.names.node();
            out.push(Change::Create {
                node,
                parent: group,
                content: Content::Surface(ContentId(node.0)),
            });
            let placed = Placed {
                node,
                space,
                rect,
                grip: Grip::Free,
                away: None,
                minimized: true,
            };
            self.windows.insert(id, placed);
            nowhere(node, rect, out);
            return;
        };
        let was = std::mem::replace(
            p,
            Placed {
                space,
                rect,
                grip: Grip::Free,
                minimized: true,
                ..*p
            },
        );
        if was.minimized {
            if was.space != space && p.away.is_none() {
                out.push(Change::Reparent {
                    node: p.node,
                    parent: group,
                });
            }
            return;
        }
        if was.is_held() {
            out.push(now(p.node, Prop::Dim(0.0)));
        }
        let seen = was.away.is_none() && was.space == turn.shown && !turn.switched;
        if !seen {
            // Nobody sees it, or it is already on its way out.
            if was.away.is_none() {
                out.push(Change::Reparent {
                    node: p.node,
                    parent: group,
                });
                nowhere(p.node, rect, out);
            }
            return;
        }
        let tag = self.names.tag();
        p.away = Some(Away {
            from: was.space,
            tag,
        });
        let by = moves.send.then_some(Vec2::new(0.0, SENT));
        go(p.node, by, tag, tree, out);
    }

    /// Window `id` is on `space` at `rect`.
    #[allow(clippy::too_many_arguments)] // one fact each, used together once
    fn window(
        &mut self,
        id: SurfaceId,
        rect: Rect,
        space: WorkspaceId,
        turn: Turn,
        order: &[WorkspaceId],
        moves: Moves,
        tree: &Tree,
        out: &mut Vec<Change>,
    ) {
        let Some(group) = self.strip.group(space) else {
            return;
        };
        let here = space == turn.shown && !turn.switched;
        let Some(p) = self.windows.get_mut(&id) else {
            let node = self.names.node();
            out.push(Change::Create {
                node,
                parent: group,
                content: Content::Surface(ContentId(node.0)),
            });
            out.push(now(node, frame(rect)));
            if here {
                open(node, moves, out);
            }
            let placed = Placed {
                node,
                space,
                rect,
                grip: Grip::Free,
                away: None,
                minimized: false,
            };
            self.windows.insert(id, placed);
            return;
        };
        let was = std::mem::replace(
            p,
            Placed {
                space,
                rect,
                minimized: false,
                grip: if p.space == space { p.grip } else { Grip::Free },
                ..*p
            },
        );
        let node = p.node;
        if was.is_held() && !p.is_held() {
            out.push(now(node, Prop::Dim(0.0)));
        }
        if was.minimized && was.away.is_none() {
            land(node, group, rect, out);
            if here {
                come(node, moves, out);
            }
            return;
        }
        match was.away {
            // Sent back before it was gone: it turns round.
            Some(away) if away.from == space && here => {
                p.away = None;
                out.extend([
                    flags(node, NodeFlags::NONE),
                    animate(node, Prop::Translate(Vec2::ZERO), ChangeKind::Send),
                    animate(node, Prop::Opacity(1.0), ChangeKind::Send),
                    animate(node, frame(rect), change_of_place(was.rect, rect)),
                ]);
            }
            // The workspace it goes to is shown: it is there.
            Some(_) if space == turn.shown => {
                p.away = None;
                land(node, group, rect, out);
                if here {
                    open(node, moves, out);
                }
            }
            // It goes on, to wherever it now belongs.
            Some(_) => {}
            None if was.space == space => {
                if turn.switched && space == turn.shown && !was.is_held() {
                    // It comes in with its workspace and moves with nothing
                    // else, whatever it was doing when that was left.
                    at_rest(node, rect, out);
                } else if was.rect != rect && !was.is_held() {
                    out.push(if here {
                        animate(node, frame(rect), change_of_place(was.rect, rect))
                    } else {
                        now(node, frame(rect))
                    });
                }
            }
            // Sent away: it goes toward its workspace and fades.
            None if was.space == turn.shown && !turn.switched => {
                let tag = self.names.tag();
                p.away = Some(Away {
                    from: was.space,
                    tag,
                });
                let at = |w| order.iter().position(|o| *o == w);
                let side = if at(space) < at(was.space) { -1.0 } else { 1.0 };
                let by = moves.send.then_some(Vec2::new(side * SENT, 0.0));
                go(node, by, tag, tree, out);
            }
            None => match turn.gone {
                // Its workspace was removed: it stays where it is seen while
                // the other one slides in under it.
                Some((from, by)) if from == was.space && space == turn.shown => {
                    if moves.spaces {
                        lift(node, by, tree, out);
                    } else {
                        out.push(Change::Reparent {
                            node,
                            parent: group,
                        });
                    }
                    // Also one that the pointer loses goes to its place.
                    if was.is_held() || was.rect != rect {
                        out.push(animate(node, frame(rect), change_of_place(was.rect, rect)));
                    }
                }
                _ => {
                    land(node, group, rect, out);
                    if here {
                        open(node, moves, out);
                    }
                }
            },
        }
    }

    /// Windows still on their way out of a workspace that is gone arrive.
    fn leave_groups(&mut self, order: &[WorkspaceId], out: &mut Vec<Change>) {
        self.arrive(|away| !order.contains(&away.from), out);
    }

    fn arrive(&mut self, which: impl Fn(Away) -> bool, out: &mut Vec<Change>) {
        for p in self.windows.values_mut() {
            if p.away.is_some_and(&which)
                && let Some(group) = self.strip.group(p.space)
            {
                p.away = None;
                self.arrived = true;
                land(p.node, group, p.rect, out);
                if p.minimized {
                    nowhere(p.node, p.rect, out);
                }
            }
        }
    }

    /// Every window that stands still is in the group of its workspace again,
    /// which is seen `by` from its place now. It stays where it is seen, and
    /// comes to its place in the group from there.
    fn join(&self, by: Vec2, tree: &Tree, out: &mut Vec<Change>) {
        for p in self.windows.values().filter(|p| is_still(tree, p.node)) {
            let space = p.away.map_or(p.space, |away| away.from);
            if let Some(parent) = self.strip.group(space) {
                let node = p.node;
                out.push(Change::Reparent { node, parent });
                shift(node, Vec2::new(-by.x, -by.y), tree, out);
            }
        }
    }

    /// The pointer takes window `id`, which is seen at `seen` in what it is
    /// in. To move it (`aside`), it stays where it is on the screen, also
    /// while the workspace it is on slides. To resize it, it stays in its
    /// workspace, beside its neighbours, and a slide waits until it is let go
    /// ([`Self::go_on`]): the pointer has the edge, and the sides that are not
    /// dragged are where the desktop has them. Returns where it was taken, on
    /// the screen or in its workspace.
    pub(super) fn hold(
        &mut self,
        id: SurfaceId,
        mut seen: Rect,
        dim: bool,
        aside: bool,
        tree: &Tree,
    ) -> Option<(Rect, Vec<Change>)> {
        // Windows that stand still: the slide brings the rest beside them, and
        // does not wait.
        let beside = self.windows.values().any(|p| is_still(tree, p.node));
        let p = self.windows.get_mut(&id).filter(|p| p.is_there())?;
        p.grip = if aside { Grip::Moved } else { Grip::Edge };
        let mut out = Vec::new();
        let slides = self.strip.is_sliding() && self.strip.shown() == Some(p.space);
        if aside && slides && !is_still(tree, p.node) {
            let by = self.strip.offset(p.space, tree)?;
            (seen.x, seen.y) = (seen.x + by.x, seen.y + by.y);
            lift(p.node, Vec2::ZERO, tree, &mut out);
        }
        if !aside && !beside {
            self.strip.wait(tree, &mut out);
        }
        out.extend([
            now(p.node, frame(seen)),
            now(p.node, Prop::Translate(Vec2::ZERO)),
            now(p.node, Prop::Dim(if dim { HELD_TILE } else { 0.0 })),
        ]);
        Some((seen, out))
    }

    /// The pointer has window `id`, which it took, at `rect`.
    pub(super) fn drag(&mut self, id: SurfaceId, rect: Rect) -> Vec<Change> {
        self.put(id, rect, Grip::Moved)
    }

    /// The pointer resizes window `id` to `rect`, or makes room for the one
    /// it resizes.
    pub(super) fn size(&mut self, id: SurfaceId, rect: Rect) -> Vec<Change> {
        self.put(id, rect, Grip::Sized)
    }

    fn put(&mut self, id: SurfaceId, rect: Rect, grip: Grip) -> Vec<Change> {
        let Some(p) = self.windows.get_mut(&id).filter(|p| p.is_there()) else {
            return Vec::new();
        };
        p.grip = grip;
        vec![now(p.node, frame(rect))]
    }

    /// The pointer lets window `id` go, seen at `seen`; the desktop has it at
    /// `rect`, or where it was. See [`super::Stage::let_go`].
    pub(super) fn let_go(
        &mut self,
        id: SurfaceId,
        seen: Rect,
        rect: Option<Rect>,
        velocity: Option<Velocity>,
    ) -> Vec<Change> {
        let Some(p) = self.windows.get_mut(&id).filter(|p| p.is_held()) else {
            return Vec::new();
        };
        let rect = rect.unwrap_or(p.rect);
        let kind = change_of_place(seen, rect);
        p.grip = Grip::Free;
        p.rect = rect;
        let placed = match velocity {
            Some(velocity) => Change::Set {
                node: p.node,
                prop: frame(rect),
                how: How::Grab {
                    kind,
                    velocity: Some(velocity),
                    delay: Duration::ZERO,
                    tag: Tag::default(),
                },
            },
            None => animate(p.node, frame(rect), kind),
        };
        let mut out = vec![placed, now(p.node, Prop::Dim(0.0))];
        self.go_on(&mut out);
        out
    }

    /// How far from its place the group of `space` is seen, and how opaque.
    pub(super) fn group_seen(&self, space: WorkspaceId, tree: &Tree) -> Option<(Vec2, f32)> {
        let Prop::Opacity(opacity) = tree.shown(self.strip.group(space)?, PropKind::Opacity)?
        else {
            return None;
        };
        Some((self.strip.offset(space, tree)?, opacity))
    }

    /// Whether workspaces are still on their way.
    pub(super) fn is_sliding(&self) -> bool {
        self.strip.is_sliding()
    }

    /// A slide that waited goes on when no edge is held any more, whatever
    /// became of the window it was of.
    fn go_on(&mut self, out: &mut Vec<Change>) {
        let edge = |p: &Placed| matches!(p.grip, Grip::Edge | Grip::Sized);
        if !self.windows.values().any(edge) {
            self.strip.go_on(&mut self.names, out);
        }
    }

    /// Whether the window of `node` is seen moving, by itself or with a
    /// workspace that slides (a nudge is too little to lose the pointer).
    pub(super) fn is_moving(&self, node: NodeId, tree: &Tree) -> bool {
        let moves = |kind| {
            let speed = tree.velocity(node, kind);
            speed.is_some_and(|v| v.0.iter().any(|c| *c != 0.0))
        };
        let slides = self.strip.is_sliding() && !is_still(tree, node);
        slides || moves(PropKind::Frame) || moves(PropKind::Translate)
    }

    /// See [`Strip::nudge`].
    pub(super) fn nudge(&mut self, toward: Vec2, far: bool, moves: Moves) -> Vec<Change> {
        let mut out = Vec::new();
        let times = if far { FAR } else { 1.0 };
        let toward = Vec2::new(toward.x * times, toward.y * times);
        self.strip.nudge(toward, moves, &mut out);
        out
    }

    /// What waited for the motions that `events` say have ended.
    pub(super) fn settled(&mut self, events: &[Event], tree: &Tree) -> Vec<Change> {
        let mut out = Vec::new();
        for event in events {
            if let Event::Finished { tag, .. } = *event
                && tag != Tag::default()
            {
                if self.strip.settled(tag, &mut out) {
                    self.join(Vec2::ZERO, tree, &mut out);
                }
                self.arrive(|away| away.tag == tag, &mut out);
            }
        }
        out
    }

    /// Everything that waits for the end of a motion happens now: the scene
    /// did not move, or could not say what has ended.
    pub(super) fn settle_all(&mut self, tree: &Tree) -> Vec<Change> {
        let mut out = Vec::new();
        self.strip.settle(&mut out);
        self.join(Vec2::ZERO, tree, &mut out);
        self.arrive(|_| true, &mut out);
        out
    }
}

/// The window of `node` stands still from now on, whatever workspaces do. The
/// group it was in is seen `by` from its place; the window is seen where it
/// was and comes to its place from there.
fn lift(node: NodeId, by: Vec2, tree: &Tree, out: &mut Vec<Change>) {
    if !is_still(tree, node) {
        out.push(Change::Reparent { node, parent: ROOT });
        shift(node, by, tree, out);
    }
}

/// The window of `node` is seen `by` from where it was, in what it is in now,
/// and comes back to its place.
fn shift(node: NodeId, by: Vec2, tree: &Tree, out: &mut Vec<Change>) {
    let Some(Prop::Translate(at)) = tree.shown(node, PropKind::Translate) else {
        return;
    };
    if by != Vec2::ZERO {
        out.push(now(
            node,
            Prop::Translate(Vec2::new(at.x + by.x, at.y + by.y)),
        ));
        out.push(animate(
            node,
            Prop::Translate(Vec2::ZERO),
            ChangeKind::Workspace,
        ));
    }
}

/// A window appears: it grows in and fades in.
fn open(node: NodeId, moves: Moves, out: &mut Vec<Change>) {
    if moves.open {
        out.push(now(node, Prop::Scale(Vec2::new(SHRUNK, SHRUNK))));
        out.push(animate(
            node,
            Prop::Scale(Vec2::new(1.0, 1.0)),
            ChangeKind::Open,
        ));
    }
    out.push(now(node, Prop::Opacity(0.0)));
    out.push(animate(node, Prop::Opacity(1.0), ChangeKind::Open));
}

/// Window `p` has closed: it shrinks and fades from how it is seen, and takes
/// no input from now on. One that is not on show just goes.
fn close(p: Placed, turn: Turn, moves: Moves, tree: &Tree, out: &mut Vec<Change>) {
    let node = p.node;
    if p.away.is_none() {
        if p.minimized || p.space != turn.shown || turn.switched {
            out.push(Change::Remove { node });
            return;
        }
        out.push(flags(node, NodeFlags::INERT));
        stop(node, ChangeKind::Close, tree, out);
        if moves.close {
            let small = Prop::Scale(Vec2::new(SHRUNK, SHRUNK));
            out.push(animate(node, small, ChangeKind::Close));
        }
        out.push(animate(node, Prop::Opacity(0.0), ChangeKind::Close));
    }
    out.push(Change::Retire { node });
}

/// The window goes away by `by`, if that may be seen, and fades. Its arrival
/// has `tag`. First of all it goes on from where it is seen, whatever
/// `interrupt` says.
fn go(node: NodeId, by: Option<Vec2>, tag: Tag, tree: &Tree, out: &mut Vec<Change>) {
    out.push(flags(node, NodeFlags::INERT));
    stop(node, ChangeKind::Send, tree, out);
    out.extend(by.map(|by| animate(node, Prop::Translate(by), ChangeKind::Send)));
    out.push(tagged(node, Prop::Opacity(0.0), ChangeKind::Send, tag));
}

/// The window was minimized and comes back to its place, from where it went.
fn come(node: NodeId, moves: Moves, out: &mut Vec<Change>) {
    if moves.send {
        out.push(now(node, Prop::Translate(Vec2::new(0.0, SENT))));
        out.push(animate(node, Prop::Translate(Vec2::ZERO), ChangeKind::Send));
    }
    out.push(now(node, Prop::Opacity(0.0)));
    out.push(animate(node, Prop::Opacity(1.0), ChangeKind::Send));
}

/// The window is not seen, and takes no input.
fn nowhere(node: NodeId, rect: Rect, out: &mut Vec<Change>) {
    at_rest(node, rect, out);
    out.push(now(node, Prop::Opacity(0.0)));
    out.push(flags(node, NodeFlags::INERT));
}

/// The window goes nowhere any more: it stays where it is seen, its speed
/// running out, while it leaves.
fn stop(node: NodeId, kind: ChangeKind, tree: &Tree, out: &mut Vec<Change>) {
    out.extend(frame_seen(tree, node).map(|(at, _)| animate(node, frame(at), kind)));
}

/// The window is in `group` at `rect`, at rest.
fn land(node: NodeId, group: NodeId, rect: Rect, out: &mut Vec<Change>) {
    out.push(Change::Reparent {
        node,
        parent: group,
    });
    out.push(flags(node, NodeFlags::NONE));
    at_rest(node, rect, out);
}

/// The window is at `rect`, and nothing of it moves.
fn at_rest(node: NodeId, rect: Rect, out: &mut Vec<Change>) {
    out.extend([
        now(node, frame(rect)),
        now(node, Prop::Translate(Vec2::ZERO)),
        now(node, Prop::Scale(Vec2::new(1.0, 1.0))),
        now(node, Prop::Opacity(1.0)),
    ]);
}
