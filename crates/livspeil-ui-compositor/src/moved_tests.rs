// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: MPL-2.0

//! What the scene says has moved, and which settings a change follows (A58).

use std::time::Duration;

use livspeil_ui_layout::Rect;
use livspeil_ui_theme::MotionConfig;

use super::*;

const FRAME: Duration = Duration::from_millis(8);

fn create(node: u64, parent: NodeId) -> Change {
    Change::Create {
        node: NodeId(node),
        parent,
        content: Content::Surface(ContentId(node)),
    }
}

fn to(node: u64, x: f32, how: How) -> Change {
    Change::Set {
        node: NodeId(node),
        prop: Prop::Frame(Rect::new(x, 0.0, 100.0, 100.0)),
        how,
    }
}

fn animate(kind: ChangeKind) -> How {
    How::Animate {
        kind,
        velocity: None,
        delay: Duration::ZERO,
        tag: Tag(1),
    }
}

fn two_at_rest(motion: &str) -> Tree {
    let mut tree = Tree::with_motion(MotionConfig::parse(motion).unwrap());
    tree.apply([create(1, ROOT), create(2, ROOT)]).unwrap();
    let _ = tree.take_moved();
    tree
}

#[test]
fn the_scene_says_what_moved_and_nothing_else() {
    let mut tree = two_at_rest("");
    assert!(tree.take_moved().is_empty(), "at rest");
    tree.apply([to(1, 50.0, animate(ChangeKind::Move))])
        .unwrap();
    assert_eq!(tree.take_moved(), [NodeId(1)]);
    tree.tick(FRAME).unwrap();
    assert_eq!(tree.take_moved(), [NodeId(1)], "only the one that moves");
    tree.tick(FRAME * 100).unwrap();
    assert_eq!(tree.take_moved(), [NodeId(1)], "its last step counts");
    tree.tick(FRAME * 101).unwrap();
    assert!(tree.take_moved().is_empty(), "it has arrived");
}

#[test]
fn what_moved_adds_up_until_it_is_taken_and_names_what_was_removed() {
    let mut tree = two_at_rest("");
    tree.apply([to(2, 5.0, How::Now)]).unwrap();
    tree.apply([Change::Remove { node: NodeId(1) }]).unwrap();
    // The root's list of children changed with it.
    assert_eq!(tree.take_moved(), [ROOT, NodeId(1), NodeId(2)]);
    assert!(tree.shown(NodeId(1), PropKind::Frame).is_none());
}

#[test]
fn a_failed_batch_moves_nothing() {
    let mut tree = two_at_rest("");
    let bad = [to(1, 5.0, How::Now), Change::Remove { node: ROOT }];
    assert!(tree.apply(bad).is_err());
    assert!(tree.take_moved().is_empty());
}

#[test]
fn a_frozen_node_does_not_move() {
    let mut tree = two_at_rest("");
    tree.apply([
        to(1, 50.0, animate(ChangeKind::Move)),
        Change::Freeze {
            node: NodeId(1),
            frozen: true,
        },
    ])
    .unwrap();
    let _ = tree.take_moved();
    tree.tick(FRAME).unwrap();
    assert!(tree.take_moved().is_empty());
}

#[test]
fn a_change_follows_the_overrides_of_its_scope() {
    let mut tree = two_at_rest("[overrides.workspaces]\nspeed = 0\n");
    tree.apply([
        to(1, 50.0, animate(ChangeKind::Workspace)),
        to(2, 50.0, animate(ChangeKind::Move)),
    ])
    .unwrap();
    let x = |tree: &Tree, node| match tree.shown(NodeId(node), PropKind::Frame) {
        Some(Prop::Frame(r)) => r.x,
        other => panic!("{other:?}"),
    };
    assert_eq!(x(&tree, 1), 50.0, "the slide is off");
    assert_eq!(x(&tree, 2), 0.0, "windows still move");
}

/// The furthest a node released at speed goes past its target.
fn overshoot(how: impl Fn(ChangeKind) -> How) -> f32 {
    let spring = "{ response = 0.3, damping = 0.4 }";
    let mut tree = two_at_rest(&format!(
        "profile = \"springy\"\n[profiles.springy]\n\
         micro = {spring}\nstandard = {spring}\nlarge = {spring}\n"
    ));
    tree.apply([to(1, 100.0, how(ChangeKind::Move))]).unwrap();
    let mut furthest = 0.0_f32;
    for i in 1..200 {
        tree.tick(FRAME * i).unwrap();
        if let Some(Prop::Frame(r)) = tree.shown(NodeId(1), PropKind::Frame) {
            furthest = furthest.max(r.x - 100.0);
        }
    }
    furthest
}

#[test]
fn only_what_a_pointer_let_go_keeps_a_persons_bounce() {
    assert!(overshoot(animate) < 0.01, "a key never overshoots");
    let released = overshoot(|kind| How::Grab {
        kind,
        velocity: None,
        delay: Duration::ZERO,
        tag: Tag(1),
    });
    assert!(released > 5.0, "{released}");
}

/// Where a node will be seen is where it is seen once the time has come.
#[test]
fn a_node_is_seen_later_where_it_was_said_it_would_be() {
    let mut tree = two_at_rest("");
    tree.apply([to(1, 300.0, animate(ChangeKind::Resize))])
        .unwrap();
    let frame = |tree: &Tree, frames| tree.shown_in(NodeId(1), PropKind::Frame, FRAME * frames);
    assert_eq!(frame(&tree, 0), tree.shown(NodeId(1), PropKind::Frame));
    for step in 1..80 {
        // One frame before `step`: so many frames from here.
        let said = [1, 3, 9].map(|ahead| frame(&tree, ahead + 1));
        tree.tick(FRAME * step).unwrap();
        assert_eq!(frame(&tree, 0), tree.shown(NodeId(1), PropKind::Frame));
        let mut later = tree.clone();
        for (ahead, said) in [1, 3, 9].into_iter().zip(said) {
            later.tick(FRAME * (step + ahead)).unwrap();
            assert_eq!(
                said,
                later.shown(NodeId(1), PropKind::Frame),
                "{step}+{ahead}"
            );
        }
    }
    assert_eq!(frame(&tree, 500), tree.model(NodeId(1), PropKind::Frame));
    assert_eq!(
        tree.shown_in(NodeId(1), PropKind::Frame, Duration::MAX),
        tree.model(NodeId(1), PropKind::Frame),
        "no time is too far"
    );
    // A stopped clock: it stays where it is.
    tree.apply([
        to(2, 300.0, animate(ChangeKind::Resize)),
        Change::Freeze {
            node: NodeId(2),
            frozen: true,
        },
    ])
    .unwrap();
    let now = tree.shown(NodeId(2), PropKind::Frame);
    assert_eq!(tree.shown_in(NodeId(2), PropKind::Frame, FRAME * 900), now);
    assert_eq!(tree.shown_in(NodeId(9), PropKind::Frame, FRAME), None);
}
