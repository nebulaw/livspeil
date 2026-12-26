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

use super::changes::{Moves, Names, animate, now, tagged};

#[derive(Clone, Copy, Debug)]
struct Group {
    node: NodeId,
    slot: i16,
    /// Seen now, or leaving.
    seen: bool,
}

/// How a switch goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turning {
    /// Workspaces slide side by side.
    Slide,
    /// Nothing moves: one fades in as the others fade.
    Fade,
}

#[derive(Debug, Default)]
pub(super) struct Strip {
    node: Option<NodeId>,
    groups: BTreeMap<WorkspaceId, Group>,
    /// The workspace that is shown, and which it was in their order.
    shown: Option<(WorkspaceId, usize)>,
    /// The switch that still runs, and the tag of the motion that ends it:
    /// one of the strip or of the shown group, which are never removed
    /// without another switch.
    turning: Option<(Tag, Turning)>,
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

    /// Whether workspaces still slide.
    pub(super) fn is_sliding(&self) -> bool {
        self.turning.is_some_and(|(_, how)| how == Turning::Slide)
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
        shown: usize,
        width: f32,
        moves: Moves,
        names: &mut Names,
        out: &mut Vec<Change>,
    ) {
        let strip = *self.node.get_or_insert_with(|| {
            let node = names.node();
            out.push(group_in(ROOT, node));
            node
        });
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
        let before = self.shown.replace((order[shown], shown));
        let Some((from, at)) = before.filter(|(from, _)| *from != order[shown]) else {
            return;
        };
        if !moves.spaces {
            self.crossfade(strip, from, order[shown], names, out);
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
        self.turning = Some((tag, Turning::Slide));
        let at = across(-f32::from(slot) * width);
        out.push(tagged(strip, at, ChangeKind::Workspace, tag));
    }

    /// Nothing moves (Reduce Motion): `to` fades in as the others fade. After
    /// a slide that still ran only `from` does: what that was taking away is
    /// gone, and `to` comes in anew, also if it was still seen beside it.
    fn crossfade(
        &mut self,
        strip: NodeId,
        from: WorkspaceId,
        to: WorkspaceId,
        names: &mut Names,
        out: &mut Vec<Change>,
    ) {
        let kind = ChangeKind::Workspace;
        let tag = names.tag();
        let before = self.turning.replace((tag, Turning::Fade));
        let slid = before.is_some_and(|(_, how)| how == Turning::Slide);
        out.push(now(strip, across(0.0)));
        for (id, g) in &mut self.groups {
            g.slot = 0;
            let shown = *id == to;
            if !shown && !g.seen {
                continue;
            }
            out.push(now(g.node, across(0.0)));
            if slid && *id != from {
                out.push(now(g.node, Prop::Opacity(0.0)));
                g.seen = false;
            }
            if shown {
                g.seen = true;
                out.push(tagged(g.node, Prop::Opacity(1.0), kind, tag));
            } else if g.seen {
                out.push(animate(g.node, Prop::Opacity(0.0), kind));
            }
        }
    }

    /// The workspaces that are not in `order` go.
    pub(super) fn remove_gone(&mut self, order: &[WorkspaceId], out: &mut Vec<Change>) {
        self.groups.retain(|id, g| {
            let stays = order.contains(id);
            if !stays {
                out.push(Change::Remove { node: g.node });
            }
            stays
        });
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
        let over = self.turning.is_some_and(|(ends, _)| ends == tag);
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
