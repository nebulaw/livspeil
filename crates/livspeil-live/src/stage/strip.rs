// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Workspaces side by side on a strip that slides.
//!
//! The strip is the one thing a switch moves, so what a second switch does to
//! a running one is the scene's rule for any property (`interrupt`, D106) and
//! needs none here. A group's slot is its place on the strip in widths: the
//! arriving one takes the slot beside the one it replaces. At rest only the
//! shown group is seen, in slot 0.

use std::collections::BTreeMap;

use livspeil_desk::WorkspaceId;
use livspeil_ui_compositor::{Change, Content, NodeId, Prop, ROOT, Tag};
use livspeil_ui_layout::Vec2;
use livspeil_ui_theme::ChangeKind;

use super::changes::{Moves, Names, animate, now, tagged};

/// How far the workspace goes toward where a key could not take the window.
const NUDGE: f32 = 8.0;

#[derive(Clone, Copy, Debug)]
struct Group {
    node: NodeId,
    slot: i16,
    /// Seen now, or leaving.
    seen: bool,
}

#[derive(Debug, Default)]
pub(super) struct Strip {
    node: Option<NodeId>,
    groups: BTreeMap<WorkspaceId, Group>,
    /// The workspace that is shown, and which it was in their order.
    shown: Option<(WorkspaceId, usize)>,
    /// The switch that still runs.
    turning: Option<Tag>,
    /// The way out of a nudge that still runs.
    nudging: Option<Tag>,
}

fn across(x: f32) -> Prop {
    Prop::Translate(Vec2::new(x, 0.0))
}

impl Strip {
    pub(super) fn shown(&self) -> Option<WorkspaceId> {
        self.shown.map(|(id, _)| id)
    }

    /// The node the windows of `space` are in.
    pub(super) fn group(&self, space: WorkspaceId) -> Option<NodeId> {
        self.groups.get(&space).map(|g| g.node)
    }

    /// The workspaces are `order` and the one at `shown` is shown. Returns
    /// how far the one shown before lies from it now, on the strip.
    pub(super) fn follow(
        &mut self,
        order: &[WorkspaceId],
        shown: usize,
        width: f32,
        moves: Moves,
        names: &mut Names,
        out: &mut Vec<Change>,
    ) -> f32 {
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
        match before {
            Some((from, at)) if from != order[shown] => {
                // Two that exist by their order now, a removed one by where
                // it was.
                let to_right = order
                    .iter()
                    .position(|o| *o == from)
                    .map_or(shown >= at, |a| shown > a);
                let from_slot = self.groups.get(&from).map_or(0, |g| g.slot);
                let slot = if moves.spaces {
                    self.slide(
                        strip,
                        (from, from_slot),
                        order[shown],
                        to_right,
                        moves.lands,
                        width,
                        names,
                        out,
                    )
                } else {
                    self.crossfade(strip, order[shown], names, out);
                    from_slot
                };
                f32::from(from_slot - slot) * width
            }
            _ => 0.0,
        }
    }

    /// Slide from the group `from` to `to`; returns the slot of `to`.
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
    ) -> i16 {
        let beside = from_slot.saturating_add(if to_right { 1 } else { -1 });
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
            } else if g.seen && *id != from && (lands || g.slot == slot) {
                // The switch before this one has landed without it, or its
                // place is taken.
                out.push(now(g.node, Prop::Opacity(0.0)));
                out.push(now(g.node, across(0.0)));
                (g.slot, g.seen) = (0, false);
            }
        }
        let tag = names.tag();
        self.turning = Some(tag);
        let at = across(-f32::from(slot) * width);
        out.push(tagged(strip, at, ChangeKind::Workspace, tag));
        slot
    }

    /// Nothing moves (Reduce Motion): the one fades in as the other fades.
    fn crossfade(
        &mut self,
        strip: NodeId,
        to: WorkspaceId,
        names: &mut Names,
        out: &mut Vec<Change>,
    ) {
        let tag = names.tag();
        self.turning = Some(tag);
        self.nudging = None;
        out.push(now(strip, across(0.0)));
        for (id, g) in &mut self.groups {
            g.slot = 0;
            if *id == to {
                g.seen = true;
                out.push(now(g.node, across(0.0)));
                out.push(tagged(
                    g.node,
                    Prop::Opacity(1.0),
                    ChangeKind::Workspace,
                    tag,
                ));
            } else if g.seen {
                out.push(now(g.node, across(0.0)));
                out.push(animate(g.node, Prop::Opacity(0.0), ChangeKind::Workspace));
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
    /// a switch, and not when workspaces do not move.
    pub(super) fn nudge(
        &mut self,
        toward: Vec2,
        moves: Moves,
        names: &mut Names,
        out: &mut Vec<Change>,
    ) {
        if !moves.spaces || self.turning.is_some() {
            return;
        }
        if let Some(node) = self.shown().and_then(|id| self.group(id)) {
            let tag = names.tag();
            self.nudging = Some(tag);
            let to = Prop::Translate(Vec2::new(toward.x * NUDGE, toward.y * NUDGE));
            out.push(tagged(node, to, ChangeKind::Move, tag));
        }
    }

    fn stop_nudge(&mut self, width: f32, out: &mut Vec<Change>) {
        self.nudging = None;
        for g in self.groups.values().filter(|g| g.seen) {
            out.push(now(g.node, across(f32::from(g.slot) * width)));
        }
    }

    /// The motion `tag` has ended.
    pub(super) fn settled(&mut self, tag: Tag, out: &mut Vec<Change>) {
        if self.turning == Some(tag) {
            self.settle(out);
        } else if self.nudging == Some(tag) {
            self.nudging = None;
            if let Some(node) = self.shown().and_then(|id| self.group(id)) {
                out.push(animate(node, across(0.0), ChangeKind::Move));
            }
        }
    }

    /// The switch is over: the shown group is in slot 0, alone.
    pub(super) fn settle(&mut self, out: &mut Vec<Change>) {
        (self.turning, self.nudging) = (None, None);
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
