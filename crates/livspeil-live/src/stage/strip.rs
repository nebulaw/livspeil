// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Workspaces side by side on a strip that slides.
//!
//! The strip is the one thing a switch moves, so what a second switch does to
//! a running one is the scene's rule for any property (`interrupt`, D106) and
//! needs none here. A group's slot is its place on the strip in widths: the
//! arriving one takes the slot beside the one it replaces. At rest only the
//! shown group is seen, in slot 0.
//!
//! What has to stand still while the strip slides is not on it: see
//! [`super::changes::Book`].

use std::collections::BTreeMap;
use std::time::Duration;

use livspeil_desk::WorkspaceId;
use livspeil_ui_compositor::{
    Change, Content, How, NodeId, Prop, PropKind, ROOT, Tag, Tree, Velocity,
};
use livspeil_ui_layout::Vec2;
use livspeil_ui_theme::ChangeKind;

use super::changes::{Moves, Names, now, tagged};

#[derive(Clone, Copy, Debug)]
struct Group {
    node: NodeId,
    slot: i16,
    /// Seen now, or leaving.
    seen: bool,
}

/// How a switch goes, and what ends it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turning {
    /// Workspaces slide side by side, until the strip's motion `Tag` ends.
    Slide(Tag),
    /// They would, but wait while the pointer holds an edge.
    Waiting,
    /// Nothing moves: one fades in as the others fade, until the motion `Tag`
    /// of the group `NodeId` ends.
    Fade(Tag, NodeId),
}

#[derive(Debug, Default)]
pub(super) struct Strip {
    node: Option<NodeId>,
    groups: BTreeMap<WorkspaceId, Group>,
    /// The workspace that is shown, and which it was in their order.
    shown: Option<(WorkspaceId, usize)>,
    /// How wide a slot is.
    width: f32,
    /// The switch that still runs.
    turning: Option<Turning>,
}

fn across(x: f32) -> Prop {
    Prop::Translate(Vec2::new(x, 0.0))
}

impl Strip {
    /// How far from its place the group of `space` is seen: where it is on the
    /// strip, and where the strip is.
    pub(super) fn offset(&self, space: WorkspaceId, tree: &Tree) -> Option<Vec2> {
        let by = |node| match tree.shown(node, PropKind::Translate)? {
            Prop::Translate(by) => Some(by),
            _ => None,
        };
        let (strip, group) = (by(self.node?)?, by(self.group(space)?)?);
        Some(Vec2::new(strip.x + group.x, strip.y + group.y))
    }

    /// Whether workspaces are still on their way, or wait to go on.
    pub(super) fn is_sliding(&self) -> bool {
        matches!(self.turning, Some(Turning::Slide(_) | Turning::Waiting))
    }

    /// Where the strip is when the shown group is in place.
    fn end(&self, width: f32) -> Prop {
        let shown = self.shown().and_then(|id| self.groups.get(&id));
        across(-f32::from(shown.map_or(0, |g| g.slot)) * width)
    }

    /// A slide stops where it is seen, until [`Self::go_on`].
    pub(super) fn wait(&mut self, tree: &Tree, out: &mut Vec<Change>) {
        let slides = matches!(self.turning, Some(Turning::Slide(_)));
        if let Some(strip) = self.node.filter(|_| slides)
            && let Some(seen) = tree.shown(strip, PropKind::Translate)
        {
            self.turning = Some(Turning::Waiting);
            out.push(now(strip, seen));
        }
    }

    /// A slide that waited goes on.
    pub(super) fn go_on(&mut self, names: &mut Names, out: &mut Vec<Change>) {
        if let Some(strip) = self.node.filter(|_| self.turning == Some(Turning::Waiting)) {
            let tag = names.tag();
            self.turning = Some(Turning::Slide(tag));
            out.push(tagged(
                strip,
                self.end(self.width),
                ChangeKind::Workspace,
                tag,
            ));
        }
    }

    /// Whether a switch still runs.
    #[cfg(test)]
    pub(super) fn is_turning(&self) -> bool {
        self.turning.is_some()
    }

    pub(super) fn shown(&self) -> Option<WorkspaceId> {
        self.shown.map(|(id, _)| id)
    }

    /// The node the windows of `space` are in.
    pub(super) fn group(&self, space: WorkspaceId) -> Option<NodeId> {
        self.groups.get(&space).map(|g| g.node)
    }

    /// The workspaces are `order` and the one at `shown` is shown.
    pub(super) fn follow(
        &mut self,
        order: &[WorkspaceId],
        (shown, width): (usize, f32),
        moves: Moves,
        tree: &Tree,
        names: &mut Names,
        out: &mut Vec<Change>,
    ) {
        let strip = *self.node.get_or_insert_with(|| {
            let node = names.node();
            out.push(group_in(ROOT, node));
            node
        });
        // A slide keeps the slots it began with.
        if !self.is_sliding() {
            self.width = width;
        }
        let first = self.shown.is_none();
        for (i, &id) in order.iter().enumerate() {
            self.groups.entry(id).or_insert_with(|| {
                let node = names.node();
                let seen = first && i == shown;
                out.push(group_in(strip, node));
                if !seen {
                    out.push(now(node, Prop::Opacity(0.0)));
                }
                Group {
                    node,
                    slot: 0,
                    seen,
                }
            });
        }
        let Some((from, at)) = self.shown.filter(|(from, _)| *from != order[shown]) else {
            self.shown = Some((order[shown], shown));
            return;
        };
        if self.turning == Some(Turning::Waiting) && moves.lands {
            // What lands first has nothing left to land by itself.
            out.push(now(strip, self.end(self.width)));
        }
        self.width = width;
        self.shown = Some((order[shown], shown));
        if !moves.spaces {
            let stays = order.contains(&from);
            self.crossfade(strip, (from, stays), order[shown], moves, tree, names, out);
            return;
        }
        // Two that exist by their order now, a removed one by where it was.
        let to_right = order
            .iter()
            .position(|o| *o == from)
            .map_or(shown >= at, |a| shown > a);
        let from_slot = self.groups.get(&from).map_or(0, |g| g.slot);
        self.slide(
            strip,
            (from, from_slot),
            order[shown],
            to_right,
            moves.lands,
            width,
            names,
            out,
        );
    }

    /// Slide from the group `from` to `to`.
    #[allow(clippy::too_many_arguments)] // one fact each, used together once
    fn slide(
        &mut self,
        strip: NodeId,
        (from, from_slot): (WorkspaceId, i16),
        to: WorkspaceId,
        to_right: bool,
        lands: bool,
        width: f32,
        names: &mut Names,
        out: &mut Vec<Change>,
    ) {
        // Beyond every one that is still seen on that side: none is replaced
        // where it is.
        let seen = self.groups.values().filter(|g| g.seen && !lands);
        let slots = seen.map(|g| g.slot).chain([from_slot]);
        let beside = if to_right {
            slots.max().map(|slot| slot.saturating_add(1))
        } else {
            slots.min().map(|slot| slot.saturating_sub(1))
        };
        let beside = beside.unwrap_or_default();
        let slot = match self.groups.get(&to) {
            // Still leaving: the strip goes back to it.
            Some(g) if g.seen => g.slot,
            _ => beside,
        };
        self.stop_nudge(width, out);
        for (id, g) in &mut self.groups {
            if *id == to {
                if !g.seen {
                    out.push(now(g.node, across(f32::from(slot) * width)));
                }
                out.push(now(g.node, Prop::Opacity(1.0)));
                (g.slot, g.seen) = (slot, true);
            } else if g.seen && *id != from && lands {
                // The switch before this one has landed without it.
                out.push(now(g.node, Prop::Opacity(0.0)));
                out.push(now(g.node, across(0.0)));
                (g.slot, g.seen) = (0, false);
            }
        }
        let tag = names.tag();
        self.turning = Some(Turning::Slide(tag));
        let at = across(-f32::from(slot) * width);
        out.push(tagged(strip, at, ChangeKind::Workspace, tag));
    }

    /// Nothing moves (Reduce Motion): `to` fades in, and what it replaces
    /// fades once it is covered. All go on from how they are seen, whatever
    /// `interrupt` says: one that landed would flash. After a slide that still
    /// ran only `from` fades: what that was taking away is gone, and `to`
    /// comes in anew, also if it was still seen beside it.
    #[allow(clippy::too_many_arguments)] // one fact each, used together once
    fn crossfade(
        &mut self,
        strip: NodeId,
        (from, stays): (WorkspaceId, bool),
        to: WorkspaceId,
        moves: Moves,
        tree: &Tree,
        names: &mut Names,
        out: &mut Vec<Change>,
    ) {
        if !stays {
            // Nothing is left to fade over it, and it has the windows of the
            // one that is gone: it is there at once.
            return self.settle(out);
        }
        let slid = self.is_sliding();
        let tag = names.tag();
        // One that is not seen yet (two switches at once) ends nothing.
        let opacity = |node| match tree.shown(node, PropKind::Opacity) {
            Some(Prop::Opacity(opacity)) => opacity,
            _ => 0.0,
        };
        let from_seen = self.group(from).is_some_and(|node| opacity(node) > 0.0);
        out.push(now(strip, across(0.0)));
        let mut last = None;
        for (id, g) in &mut self.groups {
            let shown = *id == to;
            g.slot = 0;
            if !shown && !g.seen {
                continue;
            }
            out.push(now(g.node, across(0.0)));
            g.seen = shown || !slid || *id == from;
            let goes_on = !slid || *id == from;
            let seen = if goes_on { opacity(g.node) } else { 0.0 };
            out.push(now(g.node, Prop::Opacity(seen)));
            if !g.seen {
                continue;
            }
            // The one that is over last ends the switch: the one that leaves.
            let ends = if from_seen { *id == from } else { shown };
            if ends {
                last = Some(g.node);
            }
            let (to, delay) = if shown {
                (1.0, Duration::ZERO)
            } else {
                (0.0, moves.covered)
            };
            out.push(Change::Set {
                node: g.node,
                prop: Prop::Opacity(to),
                how: How::Animate {
                    kind: ChangeKind::Workspace,
                    velocity: None,
                    delay,
                    tag: if ends { tag } else { Tag::default() },
                },
            });
        }
        self.turning = last.map(|node| Turning::Fade(tag, node));
    }

    /// The workspaces that are not in `order` go. Returns whether that ends
    /// the switch: the motion that would have is gone with one of them.
    pub(super) fn remove_gone(&mut self, order: &[WorkspaceId], out: &mut Vec<Change>) -> bool {
        let mut lost = false;
        let turning = self.turning;
        self.groups.retain(|id, g| {
            let stays = order.contains(id);
            if !stays {
                lost |= matches!(turning, Some(Turning::Fade(_, ends)) if ends == g.node);
                out.push(Change::Remove { node: g.node });
            }
            stays
        });
        if lost {
            self.settle(out);
        }
        lost
    }

    /// The shown workspace goes a little `toward` and comes back. Not during
    /// a switch, and not when nudges do not move. It is one motion to
    /// where the workspace is already, begun at a speed.
    pub(super) fn nudge(&mut self, toward: Vec2, moves: Moves, out: &mut Vec<Change>) {
        if self.turning.is_some() {
            return;
        }
        let Some(speed) = moves.nudge else {
            return;
        };
        if let Some(node) = self.shown().and_then(|id| self.group(id)) {
            let velocity = Velocity([toward.x * speed, toward.y * speed, 0.0, 0.0]);
            out.push(Change::Set {
                node,
                prop: across(0.0),
                how: How::Animate {
                    kind: ChangeKind::Nudge,
                    velocity: Some(velocity),
                    delay: Duration::ZERO,
                    tag: Tag::default(),
                },
            });
        }
    }

    /// Every group seen is in its slot, also one that a nudge has moved.
    fn stop_nudge(&self, width: f32, out: &mut Vec<Change>) {
        for g in self.groups.values().filter(|g| g.seen) {
            out.push(now(g.node, across(f32::from(g.slot) * width)));
        }
    }

    /// The motion `tag` has ended. Returns whether that was the switch.
    pub(super) fn settled(&mut self, tag: Tag, out: &mut Vec<Change>) -> bool {
        let over = match self.turning {
            Some(Turning::Slide(ends) | Turning::Fade(ends, _)) => ends == tag,
            Some(Turning::Waiting) | None => false,
        };
        if over {
            self.settle(out);
        }
        over
    }

    /// The switch is over: the shown group is in slot 0, alone.
    pub(super) fn settle(&mut self, out: &mut Vec<Change>) {
        self.turning = None;
        let shown = self.shown();
        out.extend(self.node.map(|strip| now(strip, across(0.0))));
        for (id, g) in &mut self.groups {
            let here = Some(*id) == shown;
            if here || g.seen {
                out.push(now(g.node, across(0.0)));
                out.push(now(g.node, Prop::Opacity(if here { 1.0 } else { 0.0 })));
            }
            (g.slot, g.seen) = (0, here);
        }
    }
}

fn group_in(parent: NodeId, node: NodeId) -> Change {
    Change::Create {
        node,
        parent,
        content: Content::Group,
    }
}
